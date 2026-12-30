//! Live-catalog model resolution and runtime model/effort awareness for agents spawning subagents.
//! Follows the Bitter Lesson: driven entirely by each provider's live discovered model catalog,
//! with zero hardcoded stale model tables.

use super::{resolve_agy_model, strip_effort_suffix, Hive};
use hive_protocol::{short, str_val as s};
use serde_json::Value;

const EFFORT_WORDS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "fast", "deep"];
const VENDOR_FILLER: &[&str] = &["google", "anthropic", "openai"];
const INLINE_EFFORTS: &[(&str, &str)] = &[
    ("-xhigh", "xhigh"), ("(xhigh)", "xhigh"), (" xhigh", "xhigh"), ("-high", "high"), ("(high)", "high"), (" high", "high"),
    ("-medium", "medium"), ("(medium)", "medium"), (" medium", "medium"), ("-low", "low"), ("(low)", "low"), (" low", "low"),
    ("-max", "max"), ("(max)", "max"), (" max", "max"), ("-ultra", "ultra"), ("(ultra)", "ultra"), (" ultra", "ultra"),
    ("-minimal", "minimal"), ("(minimal)", "minimal"), (" minimal", "minimal"), ("-none", "none"), ("(none)", "none"), (" none", "none"),
];

/// Early-rollover thresholds (~45–55% context window, capped at 220k tokens to prevent multi-million-token bloat).
pub const EARLY_ROLLOVER_TOKEN_CEILING: u64 = 220_000;
pub const EARLY_ROLLOVER_RATIO_BASE_PCT: u64 = 55;
pub const EARLY_ROLLOVER_RATIO_MID_PCT: u64 = 50;
pub const EARLY_ROLLOVER_RATIO_LONG_PCT: u64 = 45;
pub const EARLY_ROLLOVER_MID_TURNS: u32 = 6;
pub const EARLY_ROLLOVER_LONG_TURNS: u32 = 12;
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 400_000;

fn alpha_tokens(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| {
            !t.is_empty()
                && !t.chars().all(|c| c.is_ascii_digit())
                && !EFFORT_WORDS.contains(&t.as_str())
                && !VENDOR_FILLER.contains(&t.as_str())
        })
        .collect()
}

fn num_tokens(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()))
        .map(|t| t.to_string())
        .collect()
}

fn versions_compatible(req: &str, cand: &str) -> bool {
    let (rn, cn) = (num_tokens(req), num_tokens(cand));
    rn.is_empty() || cn.is_empty() || rn == cn
}

/// Extracts an explicit effort suffix embedded in a requested model string
/// (e.g., `"gemini-helium-low"` -> `Some("low")`, `"Gemini Helium (Medium)"` -> `Some("medium")`).
pub fn extract_inline_effort(raw_model: &str) -> Option<&'static str> {
    let low = raw_model.trim().to_ascii_lowercase();
    INLINE_EFFORTS.iter().find_map(|&(sfx, eff)| low.ends_with(sfx).then_some(eff))
}

fn is_display_model_name(raw: &str) -> bool {
    raw.chars().any(|c| c.is_whitespace() || matches!(c, '(' | ')'))
}

/// Normalizes human display names like `"Gemini Helium (Medium)"` or `"Claude Sonnet 4.5 (Medium)"`
/// into a clean lowercase hyphenated family slug (`"gemini-helium"`, `"claude-sonnet-4-5"`),
/// while leaving canonical/pinned slugs untouched.
pub(crate) fn canonicalize_display_model(raw: &str) -> String {
    let trimmed = raw.trim();
    if !is_display_model_name(trimmed) { return trimmed.to_string(); }
    let low = trimmed.to_ascii_lowercase();
    let base = INLINE_EFFORTS.iter().find_map(|&(sfx, _)| low.ends_with(sfx).then(|| trimmed[..trimmed.len() - sfx.len()].trim())).unwrap_or(trimmed);
    let parts: Vec<String> = base.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).map(|t| t.to_ascii_lowercase()).collect();
    if parts.is_empty() { trimmed.to_string() } else { parts.join("-") }
}

/// Matches a requested model name, display label, or natural shorthand (e.g., `"helium"`,
/// `"gemini-4-helium"`, `"Gemini Helium (Medium)"`, `"Gemini Carbon (High)"`, `"sonnet"`)
/// against the provider's live discovered catalog.
/// Returns `None` when nothing in the catalog matches an explicit raw slug so pinned/custom IDs
/// pass through untouched, while display names with spaces/parentheses always normalize cleanly.
pub fn match_catalog_model(provider: &str, raw_models: &[String], requested: &str, effort: &str) -> Option<String> {
    let req = requested.trim();
    if req.is_empty() {
        return None;
    }
    let inline_eff = extract_inline_effort(req);
    let eff = match effort.trim() {
        "" => inline_eff.unwrap_or(""),
        e if e.eq_ignore_ascii_case("default") => inline_eff.unwrap_or(""),
        e => e,
    };
    let is_display = is_display_model_name(req);
    if raw_models.is_empty() {
        if provider == "antigravity" && is_display {
            let fam = canonicalize_display_model(req);
            return Some(if !eff.is_empty() { format!("{fam}-{eff}") } else { fam });
        }
        return None;
    }
    if provider == "antigravity" {
        let base_req = strip_effort_suffix(req);
        if let Some(exact) = resolve_agy_model(raw_models, base_req, eff) {
            return Some(exact);
        }
        // Exact case-insensitive match on raw model slug.
        if let Some(exact_ci) = raw_models.iter().find(|m| m.eq_ignore_ascii_case(req)) {
            return resolve_agy_model(raw_models, strip_effort_suffix(exact_ci), eff).or_else(|| Some(exact_ci.clone()));
        }
        let req_toks = alpha_tokens(req);
        if req_toks.is_empty() {
            return None;
        }
        // Collect unique base families and score token-subset matches (prefer exact version match, fewest extra tokens).
        let mut families: Vec<&str> = Vec::new();
        for m in raw_models {
            let f = strip_effort_suffix(m);
            if !families.contains(&f) {
                families.push(f);
            }
        }
        if let Some(best_family) = families
            .into_iter()
            .filter_map(|fam| {
                let ft = alpha_tokens(fam);
                let ver_ok = versions_compatible(req, fam);
                if (ver_ok || is_display) && req_toks.iter().all(|rt| ft.iter().any(|x| x == rt)) {
                    let extra = ft.len().saturating_sub(req_toks.len());
                    let ver_pen = usize::from(!ver_ok) * 50;
                    // Strongly prefer non-orchestrator models unless the caller asked for orchestrator.
                    let orch_pen = usize::from(ft.iter().any(|x| x == "orchestrator") && !req_toks.iter().any(|x| x == "orchestrator")) * 10;
                    Some((ver_pen + extra + orch_pen, fam))
                } else {
                    None
                }
            })
            .min_by_key(|(score, _)| *score)
            .map(|(_, fam)| fam)
        {
            if let Some(resolved) = resolve_agy_model(raw_models, best_family, eff) {
                return Some(resolved);
            }
        }
        if is_display {
            let fam = canonicalize_display_model(req);
            return Some(if !eff.is_empty() { format!("{fam}-{eff}") } else { fam });
        }
        return None;
    }

    if let Some(exact) = raw_models.iter().find(|m| m.eq_ignore_ascii_case(req)) {
        return Some(exact.clone());
    }
    let req_toks = alpha_tokens(req);
    if req_toks.is_empty() {
        return None;
    }
    raw_models
        .iter()
        .filter_map(|m| {
            let mt = alpha_tokens(m);
            let ver_ok = versions_compatible(req, m);
            if (ver_ok || is_display) && req_toks.iter().all(|rt| mt.iter().any(|x| x == rt)) {
                let ver_pen = usize::from(!ver_ok) * 50;
                Some((ver_pen + mt.len().saturating_sub(req_toks.len()), m))
            } else {
                None
            }
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, m)| m.clone())
}

fn quota_bucket_tokens(bucket: &Value) -> Vec<String> {
    format!("{} {} {} {}", s(&bucket["group"]), s(&bucket["id"]), s(&bucket["label"]), s(&bucket["description"]))
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

pub(crate) fn is_third_party_quota_bucket(bucket: &Value) -> bool {
    let toks = quota_bucket_tokens(bucket);
    let hay = toks.join(" ");
    hay.contains("third party")
        || toks.iter().any(|t| {
            matches!(t.as_str(), "3p" | "thirdparty" | "claude" | "anthropic" | "gpt" | "openai" | "o1" | "o3" | "o4")
                || t.starts_with("gpt")
                || t.starts_with("claude")
                || t.starts_with("3p")
        })
}

pub(crate) fn is_third_party_model_slug(model: &str) -> bool {
    let fam = super::strip_effort_suffix(&canonicalize_display_model(model)).trim().to_ascii_lowercase();
    if fam.is_empty() || fam.contains("gemini") { return false; }
    super::router::is_antigravity_third_party_model(&fam)
        || fam.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| {
            matches!(t, "claude" | "opus" | "sonnet" | "haiku" | "gpt" | "o1" | "o3" | "o4")
                || t.starts_with("gpt")
                || t.starts_with("claude")
        })
}

pub(crate) fn bucket_matches_antigravity_model(model: &str, bucket: &Value) -> bool {
    let fam = super::strip_effort_suffix(&canonicalize_display_model(model)).trim().to_ascii_lowercase();
    let is_3p_bucket = is_third_party_quota_bucket(bucket);
    if fam.is_empty() { return !is_3p_bucket; }
    if is_third_party_model_slug(&fam) { return is_3p_bucket; }
    if is_3p_bucket { return false; }
    let toks = quota_bucket_tokens(bucket);
    let is_flash_model = fam.contains("flash") || fam.contains("helium");
    let is_pro_model = fam.contains("neon") || fam.contains("carbon") || fam.contains("pro");
    let mentions_flash = toks.iter().any(|t| matches!(t.as_str(), "flash" | "helium"));
    let mentions_pro = toks.iter().any(|t| matches!(t.as_str(), "pro" | "neon" | "carbon"));
    if mentions_flash && !mentions_pro && is_pro_model { return false; }
    if mentions_pro && !mentions_flash && is_flash_model { return false; }
    toks.iter().any(|t| matches!(t.as_str(), "gemini" | "google" | "neon" | "carbon" | "helium" | "flash" | "pro")) || (!mentions_flash && !mentions_pro)
}

pub(crate) fn scoped_model_quota_status(
    hive: &Hive,
    prov: &str,
    model: &str,
    quotas: &Value,
    db_drops: &std::collections::HashMap<String, (String, i64)>,
) -> super::router::ModelQuotaState {
    super::router::model_quota_status(hive, prov, model, quotas, db_drops)
}

fn format_model_annotations(
    hive: &Hive,
    prov: &str,
    model: &str,
    quotas: &Value,
    db_drops: &std::collections::HashMap<String, (String, i64)>,
    scorecard: &std::collections::HashMap<(String, String), super::router::ModelScorecard>,
) -> String {
    let mut tags: Vec<String> = Vec::new();
    match scoped_model_quota_status(hive, prov, model, quotas, db_drops) {
        super::router::ModelQuotaState::Exhausted { reset_hint, .. } => {
            if reset_hint.is_empty() {
                tags.push("EXHAUSTED".into());
            } else {
                tags.push(format!("EXHAUSTED (resets in {reset_hint})"));
            }
        }
        super::router::ModelQuotaState::LowQuota { remaining_pct, reset_hint } => {
            if reset_hint.is_empty() {
                tags.push(format!("LOW QUOTA (<15%: {remaining_pct}%)"));
            } else {
                tags.push(format!("LOW QUOTA (<15%: {remaining_pct}%, resets in {reset_hint})"));
            }
        }
        super::router::ModelQuotaState::Healthy { remaining_pct } => {
            if let Some(pct) = remaining_pct {
                if pct <= 50 {
                    tags.push(format!("{pct}% quota"));
                }
            }
        }
    }
    let fam = super::strip_effort_suffix(&canonicalize_display_model(model)).to_ascii_lowercase();
    if let Some(sc) = scorecard.get(&(prov.to_ascii_lowercase(), fam)) {
        if sc.total() >= 2 || sc.quota_err_n > 0 {
            let mut bits = Vec::new();
            if sc.total() >= 2 {
                bits.push(format!("{}% done/{}", sc.done_pct(), sc.total()));
            }
            if let Some(med) = sc.median_mins {
                bits.push(format!("{med}m med"));
            }
            if sc.quota_err_n > 0 {
                bits.push(format!("{} quota err{}", sc.quota_err_n, if sc.quota_err_n == 1 { "" } else { "s" }));
            }
            if !bits.is_empty() {
                tags.push(bits.join(", "));
            }
        }
    }
    if tags.is_empty() { String::new() } else { format!(" ({})", tags.join("; ")) }
}

fn format_provider_catalog(hive: &Hive, prov: &str, limit: usize) -> String {
    let quotas = crate::hive::quotas::provider_quotas(hive, false);
    let db_drops = super::router::recent_db_quota_drops(hive);
    let scorecard = super::router::empirical_model_scorecard_14d(hive);
    format_provider_catalog_with_state(hive, prov, limit, &quotas, &db_drops, &scorecard)
}

fn format_provider_catalog_with_state(
    hive: &Hive,
    prov: &str,
    limit: usize,
    quotas: &Value,
    db_drops: &std::collections::HashMap<String, (String, i64)>,
    scorecard: &std::collections::HashMap<(String, String), super::router::ModelScorecard>,
) -> String {
    let models = hive.provider_models(prov);
    let efforts_map = hive.provider_efforts(prov);
    let star_eff = efforts_map.get("*").cloned().unwrap_or_default();
    models
        .iter()
        .take(limit)
        .map(|m| {
            let effs = efforts_map.get(m).filter(|v| !v.is_empty()).unwrap_or(&star_eff);
            let ann = format_model_annotations(hive, prov, m, quotas, db_drops, scorecard);
            if effs.is_empty() {
                format!("{m}{ann}")
            } else {
                format!("{m} [{}]{ann}", effs.join("|"))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Builds a concise live quota + 14-day empirical model scorecard block for Orchestrator,
/// Consolidation Manager, and Lead Agents so all control-plane agents route around exhausted buckets.
pub fn build_quota_and_scorecard_summary(hive: &Hive) -> String {
    let quotas = crate::hive::quotas::provider_quotas(hive, false);
    let db_drops = super::router::recent_db_quota_drops(hive);
    let scorecard = super::router::empirical_model_scorecard_14d(hive);
    let provs = configured_providers(hive, hive.engine_name());
    let mut lines: Vec<String> = Vec::new();
    for prov in &provs {
        let cat = format_provider_catalog_with_state(hive, prov, 10, &quotas, &db_drops, &scorecard);
        if !cat.is_empty() {
            lines.push(format!("- `{prov}`: {cat}"));
            continue;
        }
        let ann = format_model_annotations(hive, prov, "", &quotas, &db_drops, &scorecard);
        if !ann.is_empty() {
            lines.push(format!("- `{prov}`{ann}"));
        }
    }
    // Surface any live quota buckets or recent DB drops on providers outside `provs` (e.g. codex/claude snapshots).
    for (p, pval) in quotas["providers"].as_object().into_iter().flatten() {
        if provs.iter().any(|x| x.eq_ignore_ascii_case(p)) { continue; }
        let b_str: Vec<String> = pval["buckets"].as_array().into_iter().flatten().filter_map(|b| {
            let pct = b["remaining_pct"].as_i64()?;
            let lbl = s(&b["label"]);
            let tag = if pct <= 0 { "EXHAUSTED".into() } else if pct < 15 { format!("LOW QUOTA (<15%: {pct}%)") } else { format!("{pct}%") };
            Some(format!("{lbl}: {tag}"))
        }).collect();
        if !b_str.is_empty() {
            lines.push(format!("- `{p}` quotas: {}", b_str.join(", ")));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "Live provider/model quotas & 14-day empirical scorecard:\n{}\n\
         - Auto-failover routing rule: NEVER pick models tagged `EXHAUSTED`; avoid `LOW QUOTA (<15%)` unless required. Route to the highest-scoring healthy available provider/model.",
        lines.join("\n")
    )
}

fn configured_providers(hive: &Hive, primary: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in [primary, hive.engine_name()] {
        if !p.is_empty() && !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    }
    let stub = hive.is_stub();
    for other in ["antigravity", "claude", "codex"] {
        if out.iter().any(|x| x == other) {
            continue;
        }
        let available = if stub {
            hive.model_cache.lock().unwrap().contains_key(other)
        } else {
            hive.resolve_engine(other).is_ok()
        };
        if available {
            out.push(other.to_string());
        }
    }
    out
}

/// Builds an actionable validation error when `spawn_subagent` omits `provider`, `model`, or `effort`,
/// listing the missing parameter(s) and live available providers/models/efforts from `hive`.
pub(crate) fn missing_subagent_runtime_error(hive: &Hive, parent_provider: &str, missing: &[&str]) -> String {
    let mut sections: Vec<String> = Vec::new();
    for prov in configured_providers(hive, parent_provider) {
        let cat = format_provider_catalog(hive, &prov, 12);
        if !cat.is_empty() {
            sections.push(format!("{prov}: {cat}"));
        } else {
            let effs = hive.provider_efforts(&prov).get("*").cloned().unwrap_or_default();
            let eff_str = if effs.is_empty() { "low|medium|high|xhigh".into() } else { effs.join("|") };
            sections.push(format!("{prov} (efforts: {eff_str})"));
        }
    }
    let catalog_hint = if sections.is_empty() {
        "Use a configured provider (antigravity|claude|codex), canonical model slug, and effort (low|medium|high|xhigh|max).".to_string()
    } else {
        format!("Live available providers/models/efforts — {}.", sections.join(" ; "))
    };
    format!(
        "spawn_subagent requires explicit non-empty `provider`, `model`, and `effort` (missing: {}). {} Retry with canonical model slugs (not display names).",
        missing.join(", "),
        catalog_hint
    )
}

pub(crate) fn validate_subagent_runtime(hive: &Hive, task: i64, a: &Value) -> Result<(), String> {
    // Allow `"auto"` for `model` and/or `effort` (routed adaptively); only reject omitted/blank values.
    let missing: Vec<&str> = ["provider", "model", "effort"]
        .into_iter()
        .filter(|k| s(&a[*k]).trim().is_empty())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let p_prov = hive
        .db
        .get("select provider from tasks where id=?", crate::args!(task))
        .map(|r| s(&r["provider"]))
        .unwrap_or_default();
    Err(missing_subagent_runtime_error(hive, &p_prov, &missing))
}

pub(crate) fn apply_origin_runtime(hive: &Hive, req: &mut Value, origin_task: i64) {
    let origin_row = (origin_task > 0)
        .then(|| hive.db.get("select provider, model, effort from tasks where id=?", crate::args!(origin_task)))
        .flatten();
    let (prov, mdl, eff) = resolve_direct_runtime(hive, req, origin_row.as_ref());
    if !prov.is_empty() { req["provider"] = serde_json::json!(prov); }
    if !mdl.is_empty() { req["model"] = serde_json::json!(mdl); } else if let Some(obj) = req.as_object_mut() { obj.remove("model"); }
    if !eff.is_empty() { req["effort"] = serde_json::json!(eff); } else if let Some(obj) = req.as_object_mut() { obj.remove("effort"); }
}

/// Builds a concise, live-catalog-grounded model & effort awareness block for worker instructions.
/// Skips leaf subagents to preserve prompt budget.
pub fn build_runtime_model_guidance(hive: &Hive, task: &Value, is_subagent: bool) -> String {
    if is_subagent {
        return String::new();
    }
    let req_prov = s(&task["provider"]);
    let Ok(eng) = hive.resolve_engine(&req_prov) else {
        return String::new();
    };
    let prov = Hive::engine_id(&eng);
    let (resolved_m, cur_eff) = hive
        .resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))
        .unwrap_or_else(|_| {
            let (dm, de) = Hive::default_for_engine(&eng);
            (dm.to_string(), de.to_string())
        });
    let cur_fam = super::model_family(&eng, &resolved_m);
    let mut catalog_lines = String::new();
    let primary_cat = format_provider_catalog(hive, prov, 12);
    if !primary_cat.is_empty() {
        catalog_lines.push_str(&format!("- Live `{prov}` models & efforts: {primary_cat}.\n"));
    }
    let mut other_parts: Vec<String> = Vec::new();
    for other in configured_providers(hive, prov).into_iter().filter(|p| p != prov) {
        let cat = format_provider_catalog(hive, &other, 8);
        if !cat.is_empty() {
            other_parts.push(format!("`{other}`: {cat}"));
        }
    }
    if !other_parts.is_empty() {
        catalog_lines.push_str(&format!("- Other configured providers: {}.\n", other_parts.join("; ")));
    }

    format!(
        "\nRuntime & subagent model routing:\n\
         - Your current runtime: `{prov}` · `{cur_fam}` · effort=`{cur_eff}`.\n\
         {catalog_lines}\
         - Live quota & scorecard awareness: NEVER pick models tagged `EXHAUSTED`; avoid `LOW QUOTA (<15%)` unless required. Prefer the highest-scoring healthy available provider/model (auto-routing around exhausted third-party buckets to healthy native models).\n\
         - `provider`, `model`, and `effort` are REQUIRED on every `spawn_subagent(title, prompt, provider, model, effort)` call — deliberately choose a provider, canonical model slug from the live catalog above (never parenthesized display names), and reasoning effort (or `\"auto\"` for adaptive routing) to match task complexity and conserve weekly quota instead of inheriting a flagship model blindly. Default MOST subagents to a healthy fast-tier model from the live catalog above with `low` or `medium` effort (or `\"auto\"`): Phone-control (`phone_*`, iPhone/screen recording/tapping loops), interactive GUI/browser automation (`mac_input`, `browser_click`, `browser_type`), bulk web scraping/crawling/batch extraction, read-only lookups/audits/mockups/research/triage, AND simple/bounded UI, CSS, layout, spacing, alignment, copy, button/badge, icon/SVG, or 1–2 file tweaks. Reserve flagship models (`medium` or `high`) strictly for complex multi-file architecture, concurrency/distributed state, subtle debugging, ML/math/compilers, security, or high-risk migrations — avoid `xhigh`/`max` on routine subagents.\n\
         - Split unrelated deliverables (e.g. website/UI edits vs long video renders or ML training) into separate disjoint subagents with minimal `writes[]` so fast tracks run in parallel instead of queueing behind slow jobs.\n\
         - To switch an already-running subagent's provider, model, or effort live as complexity or latency needs change, call `handoff(action=\"reconfigure\", task=<id>, provider=..., model=..., effort=...)`.\n"
    )
}


/// Principled routing tier: fast catalog tier for read-only scans, phone/GUI loops, bulk scraping, and simple bounded UI/CSS/copy tweaks; `FullRigor` for complex engineering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutingTier { FullRigor, FastReadOnlyScan, FastDeviceControl, FastBulkScrape, FastBoundedUiWrite }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdaptiveRoute { pub tier: RoutingTier, pub provider: String, pub model: String, pub effort: String, pub reason: &'static str }
const HIGH_RIGOR_ROLES: &[&str] = &["coder", "coding", "engineer", "developer", "implementer", "implementation", "architect", "architecture", "debugger", "debugging", "verifier", "verification", "reviewer", "review", "tester", "testing", "writer", "editor", "builder", "security", "fix", "patch", "refactor", "migration", "deploy", "deployment"];
const HIGH_RIGOR_TOKENS: &[&str] = &["implement", "implementation", "implementing", "edit", "editing", "modify", "modifying", "modification", "mutate", "mutating", "write", "writing", "rewrite", "rewriting", "patch", "patching", "refactor", "refactoring", "migrate", "migration", "migrating", "fix", "fixing", "hotfix", "bugfix", "coding", "deploy", "deploying", "deployment", "release", "releasing", "commit", "committing", "push", "pushing", "architect", "architecture", "architectural", "design", "redesign", "rfc", "debug", "debugging", "debugger", "diagnose", "diagnosis", "rootcause", "crash", "deadlock", "race", "regression", "bisect", "repro", "reproduce", "verify", "verifying", "verification", "verifier", "validate", "validation", "test", "tests", "testing", "unittest", "e2e", "review", "reviewing", "reviewer", "security", "vulnerability", "vulnerabilities", "exploit", "cve", "pentest", "compliance", "correctness", "proof", "prove", "formal", "benchmark", "benchmarks"];
const HIGH_RIGOR_PHRASES: &[&str] = &["root cause", "code review", "pr review", "pull request", "security audit", "architecture review", "write code", "edit file", "edit files", "fix bug", "make changes", "apply patch"];
const CODE_RIGOR_EXTRA_PHRASES: &[&str] = &["source code", "unit test", "cargo test", "build error", "compile error", "type error"];
const CODE_RIGOR_EXTRA_TOKENS: &[&str] = &["compiler", "compile", "compiling", "backend", "frontend", "cargo", "rustc", "svelte", "sveltekit", "typescript", "javascript", "python", "swift", "rust", "sql", "sqlite", "endpoint", "endpoints", "codebase", "schema"];
const NON_CODE_RIGOR_WORDS: &[&str] = &["test", "tests", "testing", "verify", "verifying", "verification", "verifier", "validate", "validation", "write", "writing", "design", "push", "pushing", "release", "releasing", "check", "benchmark", "benchmarks", "e2e", "fix", "fixing"];
const DEVICE_CONTROL_ROLES: &[&str] = &["phone", "phone_control", "device_control", "gui", "gui_automation", "ui_automation", "browser_automation", "mobile_control"];
const DEVICE_CONTROL_PHRASES: &[&str] = &["phone_", "phone control", "phone-control", "iphone", "ipad", "screen recording", "screen-recording", "record video", "record screen", "mac_input", "windows_input", "browser_click", "browser_type", "browser_scroll", "browser_open", "browser_navigate", "browser_screenshot", "gui control", "gui automation", "ui automation", "tap loop", "tapping loop"];
const DEVICE_CONTROL_TOKENS: &[&str] = &["iphone", "ipad", "gui", "tap", "tapping", "swipe", "swiping", "screenrecord"];
const SIMPLE_DEVICE_LOOP_TERMS: &[&str] = &["phone_screenshot", "screenshot", "tap", "tapping", "swipe", "swiping", "screen recording", "screen-recording", "record video", "record screen", "phone_open_app", "phone_unlock"];
const FAST_SCAN_ROLES: &[&str] = &["read_only", "read-only", "readonly", "research", "researcher", "lookup", "triage", "scan", "scanner", "explorer", "scout", "index", "catalog"];
const FAST_SCAN_KINDS: &[&str] = &["read_only", "read-only", "readonly", "research", "lookup", "triage", "scan", "audit", "inventory", "index", "summary", "summarize", "classify", "extract", "metadata"];
const DATA_OUTPUT_EXTS: &[&str] = &[".json", ".jsonl", ".ndjson", ".csv", ".tsv", ".txt", ".xml", ".yaml", ".yml", ".md", ".parquet", ".xlsx", ".xls", ".sqlite", ".db", ".log"];
const PROJECT_CONFIG_FILES: &[&str] = &["package.json", "package-lock.json", "tsconfig.json", "jsconfig.json", "composer.json", "manifest.json", "settings.json", "launch.json", "tasks.json", "project.json", "deno.json", "biome.json", "vercel.json", "netlify.json", "turbo.json", "nx.json", "cargo.toml", "pyproject.toml", "go.mod", "pubspec.yaml", "docker-compose.yml", "docker-compose.yaml"];
fn is_unset_runtime(raw: &str) -> bool { matches!(raw.trim().to_ascii_lowercase().as_str(), "" | "auto" | "default") }
fn is_data_file_path(tok: &str) -> bool {
    let low = tok.trim().to_ascii_lowercase();
    let base = low.rsplit(['/', '\\']).next().unwrap_or(&low);
    !PROJECT_CONFIG_FILES.contains(&base) && !base.starts_with(".eslint") && !base.starts_with(".prettier") && DATA_OUTPUT_EXTS.iter().any(|ext| base.ends_with(ext) && base.len() > ext.len())
}
fn is_data_output_write(tok: &str) -> bool {
    let low = tok.trim().to_ascii_lowercase();
    low.is_empty() || ["device:", "account:", "phone:", "browser:", "app:", "ui:", "session:", "data:", "output:"].iter().any(|p| low.starts_with(p)) || is_data_file_path(&low)
}
fn has_non_data_writes(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => a.iter().any(|v| v.as_str().map(|x| !is_data_output_write(x)).unwrap_or(!v.is_null())),
        Value::String(st) => match st.trim() { "" | "[]" => false, t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_non_data_writes(&v)).unwrap_or(true), t => !is_data_output_write(t) },
        _ => true,
    }
}
fn has_data_file_writes(val: &Value) -> bool {
    match val {
        Value::Array(a) => a.iter().any(|v| v.as_str().is_some_and(is_data_file_path)),
        Value::String(st) => match st.trim() { "" | "[]" => false, t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_data_file_writes(&v)).unwrap_or(false), t => is_data_file_path(t) },
        _ => false,
    }
}
fn is_coding_or_rigor_intent_opts(role: &str, kind: &str, combined: &str, for_scrape: bool) -> bool {
    let has_code_ext = combined.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`' | ',' | ';')).any(|tok| {
        if for_scrape && (tok.starts_with("http://") || tok.starts_with("https://")) { return false; }
        let t = tok.trim_end_matches(['.', ':', '!', '?']);
        [".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".svelte", ".vue", ".swift", ".py", ".go", ".c", ".cpp", ".h", ".sql", ".toml", ".css", ".html", ".sh"].iter().any(|ext| t.ends_with(ext) && t.len() > ext.len())
    });
    let code_role = |r: &str| !matches!(r, "tester" | "testing" | "verifier" | "verification" | "extractor" | "scraper" | "crawler") && (HIGH_RIGOR_ROLES.contains(&r) || matches!(r, "compiler" | "backend" | "frontend"));
    code_role(role) || code_role(kind) || has_code_ext
        || HIGH_RIGOR_PHRASES.iter().chain(CODE_RIGOR_EXTRA_PHRASES).any(|p| combined.contains(p))
        || combined.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| !t.is_empty() && !(if for_scrape { matches!(t, "write" | "writing") } else { NON_CODE_RIGOR_WORDS.contains(&t) }) && (HIGH_RIGOR_TOKENS.contains(&t) || CODE_RIGOR_EXTRA_TOKENS.contains(&t)))
}
fn spec_role_kind_text(spec: &Value) -> (String, String, String) {
    let (role, kind) = (s(&spec["role"]).trim().to_ascii_lowercase(), s(&spec["kind"]).trim().to_ascii_lowercase());
    let prompt = { let p = s(&spec["prompt"]); if p.trim().is_empty() { s(&spec["quote"]) } else { p } };
    (role.clone(), kind.clone(), format!("{role} {kind} {} {prompt}", s(&spec["title"])).to_ascii_lowercase())
}
pub fn is_bulk_scrape_intent(spec: &Value) -> bool {
    if spec["owner_override"] == true || spec["preserve_rigor"] == true || spec["full_rigor"] == true { return false; }
    let (role, kind, combined) = spec_role_kind_text(spec);
    if has_non_data_writes(&spec["writes"]) || is_coding_or_rigor_intent_opts(&role, &kind, &combined, true) { return false; }
    let toks: Vec<&str> = combined.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let has_scrape_stem = toks.iter().any(|t| t.starts_with("scrap") || t.starts_with("crawl") || t.starts_with("spider") || t.starts_with("harvest") || t.starts_with("paginat"));
    let has_batch_quant = toks.iter().any(|t| matches!(*t, "bulk" | "batch" | "all" | "every") || t.parse::<u32>().is_ok_and(|n| n >= 10));
    let has_extract_act = toks.iter().any(|t| t.starts_with("extract") || matches!(*t, "fetch" | "collect" | "download"));
    let has_data_target = has_data_file_writes(&spec["writes"]) || combined.contains("http://") || combined.contains("https://") || DATA_OUTPUT_EXTS.iter().any(|ext| combined.contains(ext));
    has_scrape_stem || (has_batch_quant && has_extract_act && has_data_target)
}
fn has_non_device_writes(val: &Value) -> bool {
    let is_tag = |tok: &str| ["device:", "account:", "phone:", "browser:", "app:", "ui:", "session:"].iter().any(|p| tok.trim().to_ascii_lowercase().starts_with(p));
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => a.iter().any(|v| v.as_str().map(|x| !x.trim().is_empty() && !is_tag(x)).unwrap_or(!v.is_null())),
        Value::String(st) => match st.trim() {
            "" | "[]" => false,
            t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_non_device_writes(&v)).unwrap_or(true),
            t => !is_tag(t),
        },
        _ => true,
    }
}
fn is_coding_or_rigor_intent(role: &str, kind: &str, combined: &str) -> bool { is_coding_or_rigor_intent_opts(role, kind, combined, false) }
fn is_device_control_intent(spec: &Value, role: &str, kind: &str, combined: &str) -> bool {
    if DEVICE_CONTROL_ROLES.contains(&role) || DEVICE_CONTROL_ROLES.contains(&kind) || DEVICE_CONTROL_PHRASES.iter().any(|p| combined.contains(p))
        || combined.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| !t.is_empty() && DEVICE_CONTROL_TOKENS.contains(&t)) { return true; }
    let w_str = spec["writes"].to_string().to_ascii_lowercase();
    (w_str.contains("device:") || w_str.contains("phone:") || w_str.contains("browser:"))
        && ["screenshot", "record", "click", "type", "open", "unlock", "scroll", "navigate", "control", "tap", "swipe"].iter().any(|w| combined.contains(w))
}
fn has_non_empty_writes(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => a.iter().any(|v| v.as_str().map(|x| !x.trim().is_empty()).unwrap_or(!v.is_null())),
        Value::String(st) => match st.trim() { "" | "[]" => false, t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_non_empty_writes(&v)).unwrap_or(true), _ => true },
        _ => true,
    }
}
fn is_simple_ui_tweak_intent(spec: &Value, combined: &str) -> bool {
    const UI_CUES: &[&str] = &["align", "right-align", "left-align", "center", "spacing", "padding", "margin", "width", "cap ", "column", "default", "toggle", "button", "cta", "badge", "pill", "subtitle", "label", "copy", "logo", "icon", "svg", "favicon", "border", "color", "font", "css", "declutter", "hide", "remove stray", "rename"];
    const HARD_CUES: &[&str] = &["architect", "architecture", "compiler", "concurrency", "deadlock", "race", "migration", "schema", "sqlite", "database", "auth", "oauth", "security", "vulnerability", "encryption", "crypto", "kernel", "ffmpeg", "training", "pytorch", "onnx", "model", "shader", "protocol", "scheduler", "failover", "refactor", "consolidat", "restructur", "backend", "endpoint", "api/"];
    let has_ui = UI_CUES.iter().any(|c| combined.contains(c));
    if !has_ui || HARD_CUES.iter().any(|c| combined.contains(c)) { return false; }
    let w_arr = spec["writes"].as_array();
    if w_arr.is_some_and(|a| a.len() > 4) { return false; }
    let bad_ext = |p: &str| [".rs", ".sql", ".py", ".go", ".c", ".cpp", ".sh", ".toml"].iter().any(|e| p.to_ascii_lowercase().ends_with(e));
    !w_arr.into_iter().flatten().filter_map(Value::as_str).any(bad_ext) && !combined.split_whitespace().any(|t| bad_ext(t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.')))
}
fn classify_routing_tier_with_reason(spec: &Value, is_subagent: bool) -> (RoutingTier, &'static str) {
    if !is_subagent { return (RoutingTier::FullRigor, "top-level owner task -> full rigor"); }
    if spec["owner_override"] == true || spec["preserve_rigor"] == true || spec["full_rigor"] == true { return (RoutingTier::FullRigor, "explicit rigor override preserved"); }
    let mode = { let m = s(&spec["mode"]).trim().to_ascii_lowercase(); if m.is_empty() { s(&spec["subagent_mode"]).trim().to_ascii_lowercase() } else { m } };
    let is_ro_mode = matches!(mode.as_str(), "readonly" | "read_only" | "read-only");
    let (role, kind, combined) = spec_role_kind_text(spec);
    if is_device_control_intent(spec, &role, &kind, &combined) && !has_non_device_writes(&spec["writes"]) && !is_coding_or_rigor_intent(&role, &kind, &combined) { return (RoutingTier::FastDeviceControl, "interactive phone/GUI/browser control -> healthy fast tier"); }
    if is_bulk_scrape_intent(spec) { return (RoutingTier::FastBulkScrape, "bulk scraping/crawling/batch extraction -> healthy fast tier"); }
    if is_simple_ui_tweak_intent(spec, &combined) { return (RoutingTier::FastBoundedUiWrite, "simple bounded UI/CSS/copy tweak -> healthy fast tier"); }
    if !is_unset_runtime(&s(&spec["model"])) || !is_unset_runtime(&s(&spec["effort"])) { return (RoutingTier::FullRigor, "explicit model/effort override preserved"); }
    if mode == "write" || spec["read_only"] == false || spec["readonly"] == false || has_non_empty_writes(&spec["writes"]) { return (RoutingTier::FullRigor, "writable task -> full rigor"); }
    if HIGH_RIGOR_ROLES.contains(&role.as_str()) || HIGH_RIGOR_ROLES.contains(&kind.as_str()) || HIGH_RIGOR_PHRASES.iter().any(|p| combined.contains(p)) || combined.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| !t.is_empty() && HIGH_RIGOR_TOKENS.contains(&t)) { return (RoutingTier::FullRigor, "coding/architecture/verification/review intent -> full rigor"); }
    if is_ro_mode || spec["read_only"] == true || spec["readonly"] == true || FAST_SCAN_ROLES.contains(&role.as_str()) || FAST_SCAN_KINDS.contains(&kind.as_str()) { return (RoutingTier::FastReadOnlyScan, "strictly bounded read-only/research/triage scan"); }
    (RoutingTier::FullRigor, "default full rigor")
}
pub fn classify_routing_tier(spec: &Value, is_subagent: bool) -> RoutingTier { classify_routing_tier_with_reason(spec, is_subagent).0 }
fn fast_tier_rank(provider: &str, model: &str) -> Option<u8> {
    let low = model.trim().to_ascii_lowercase();
    let toks: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    if toks.is_empty() || toks.iter().any(|t| matches!(*t, "orchestrator" | "opus" | "neon" | "pro"))
        || !toks.iter().any(|t| matches!(*t, "helium" | "flash" | "haiku" | "mini" | "nano" | "lite" | "fast" | "small" | "spark")) { return None; }
    if provider.eq_ignore_ascii_case("antigravity") {
        return Some(if super::router::is_antigravity_third_party_model(&low) { 3 } else if toks.iter().any(|t| matches!(*t, "helium" | "flash")) { 0 } else { 1 });
    }
    Some(if toks.iter().any(|t| matches!(*t, "flash" | "helium" | "haiku" | "mini")) { 0 } else { 1 })
}
pub fn is_fast_tier_model(model: &str) -> bool { fast_tier_rank("", model).is_some() }
fn ranked_fast_families(provider: &str, raw_models: &[String]) -> Vec<String> {
    let prov = provider.trim().to_ascii_lowercase();
    let (mut seen, mut out): (Vec<String>, Vec<(u8, usize, String)>) = (Vec::new(), Vec::new());
    for (idx, raw) in raw_models.iter().enumerate() {
        let fam = canonicalize_display_model(if prov == "antigravity" { strip_effort_suffix(raw) } else { raw.as_str() });
        if !fam.is_empty() && !seen.iter().any(|x| x.eq_ignore_ascii_case(&fam)) { seen.push(fam.clone()); if let Some(rank) = fast_tier_rank(&prov, &fam) { out.push((rank, idx, fam)); } }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out.into_iter().map(|(_, _, fam)| fam).collect()
}
pub fn pick_fast_catalog_model(provider: &str, raw_models: &[String]) -> Option<String> { ranked_fast_families(provider, raw_models).into_iter().next() }
fn pick_healthy_fast_model(hive: &Hive, provider: &str) -> Option<String> {
    let prov = provider.trim().to_ascii_lowercase();
    let fams = ranked_fast_families(&prov, &hive.provider_models(&prov));
    if prov.is_empty() || fams.is_empty() { return None; }
    let (quotas, db_drops, quarantined) = (crate::hive::quotas::provider_quotas(hive, false), super::router::recent_db_quota_drops(hive), super::router::quarantined_models_7d(hive));
    fams.into_iter().find(|fam| !quarantined.contains(&(prov.clone(), fam.to_ascii_lowercase())) && matches!(scoped_model_quota_status(hive, &prov, fam, &quotas, &db_drops), super::router::ModelQuotaState::Healthy { .. }))
}
fn ranked_available_verifier_models(hive: &Hive, prov: &str, quotas: &Value, db_drops: &std::collections::HashMap<String, (String, i64)>, quarantined: Option<&std::collections::HashSet<(String, String)>>) -> Vec<String> {
    if prov.is_empty() || !super::router::is_provider_available(hive, prov) { return Vec::new(); }
    let def_fam = super::provider_default(prov).map(|(dm, _)| canonicalize_display_model(strip_effort_suffix(dm)).to_ascii_lowercase()).unwrap_or_default();
    let (mut seen, mut ranked): (Vec<String>, Vec<(u16, usize, String)>) = (Vec::new(), Vec::new());
    for (idx, raw) in hive.provider_models(prov).iter().enumerate() {
        let fam = canonicalize_display_model(if prov == "antigravity" { strip_effort_suffix(raw) } else { raw.as_str() });
        let fl = fam.to_ascii_lowercase();
        if fam.is_empty() || fl.contains("orchestrator") || seen.contains(&fl) || quarantined.is_some_and(|q| q.contains(&(prov.to_string(), fl.clone()))) { continue; }
        seen.push(fl.clone());
        let q_pen: u16 = match scoped_model_quota_status(hive, prov, &fam, quotas, db_drops) { super::router::ModelQuotaState::Exhausted { .. } => continue, super::router::ModelQuotaState::LowQuota { .. } => 100, super::router::ModelQuotaState::Healthy { .. } => 0 };
        let tp_pen = if prov == "antigravity" && is_third_party_model_slug(&fl) { 50 } else { 0 };
        let tier_pen: u16 = if q_pen == 0 && fast_tier_rank(prov, &fam).is_some() { fast_tier_rank(prov, &fam).unwrap() as u16 }
            else if !def_fam.is_empty() && fl == def_fam { 10 } else if fl.contains("carbon") || fl.contains("sonnet") { 11 }
            else if fl.contains("neon") || fl.contains("pro") || fl.contains("opus") { 12 } else { 14 };
        ranked.push((q_pen + tp_pen + tier_pen, idx, fam));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, f)| f).collect()
}
pub(crate) fn provider_has_available_verifier_model(hive: &Hive, provider: &str, quotas: &Value, db_drops: &std::collections::HashMap<String, (String, i64)>) -> bool {
    let prov = provider.trim().to_ascii_lowercase();
    super::router::is_provider_available(hive, &prov) && (!ranked_available_verifier_models(hive, &prov, quotas, db_drops, None).is_empty()
        || (hive.provider_models(&prov).is_empty() && super::provider_default(&prov).is_some_and(|(dm, _)| !matches!(scoped_model_quota_status(hive, &prov, dm, quotas, db_drops), super::router::ModelQuotaState::Exhausted { .. }))))
}
pub(crate) fn select_fast_verifier_model(hive: &Hive, eng: &super::Engine, effort: &str) -> Result<(String, String), String> {
    let prov = Hive::engine_id(eng);
    if !super::router::is_provider_available(hive, prov) {
        let r = s(&super::router::provider_health(hive, prov)["reason"]);
        return Err(if r.is_empty() { format!("{prov} provider is unavailable") } else { format!("{prov} provider unavailable: {r}") });
    }
    let (quotas, db_drops, quarantined) = (crate::hive::quotas::provider_quotas(hive, false), super::router::recent_db_quota_drops(hive), super::router::quarantined_models_7d(hive));
    for fam in ranked_available_verifier_models(hive, prov, &quotas, &db_drops, Some(&quarantined)) {
        if let Ok(sel) = hive.resolve_worker_selection(eng, &fam, effort) { return Ok(sel); }
    }
    if hive.provider_models(prov).is_empty() {
        let (dm, de) = Hive::default_for_engine(eng);
        if !matches!(scoped_model_quota_status(hive, prov, dm, &quotas, &db_drops), super::router::ModelQuotaState::Exhausted { .. }) { return Ok((dm.to_string(), super::normalize_effort(eng, effort, de))); }
    }
    Err(format!("{prov} has no available non-exhausted verifier model"))
}
/// Principled adaptive router: healthy fast catalog tier + `medium` ONLY for bounded read-only/research/triage subagents; full rigor otherwise.
pub fn select_adaptive_route(hive: &Hive, spec: &Value, parent_row: Option<&Value>, is_subagent: bool) -> AdaptiveRoute {
    let (tier, reason) = classify_routing_tier_with_reason(spec, is_subagent);
    if tier == RoutingTier::FullRigor {
        let (mut prov, mut mdl, mut eff) = resolve_direct_runtime_base(hive, spec, parent_row);
        if prov.is_empty() { prov = hive.engine_name().into(); }
        let exp_eff = !is_unset_runtime(&s(&spec["effort"])) || extract_inline_effort(&s(&spec["model"])).is_some();
        if let Ok(eng) = hive.resolve_engine(&prov) {
            prov = Hive::engine_id(&eng).into();
            if !exp_eff && eff.trim().is_empty() { eff = super::normalize_effort(&eng, "high", "high"); }
            if mdl.trim().is_empty() { if let Ok((rm, re)) = hive.resolve_worker_selection(&eng, "", &eff) { mdl = canonicalize_display_model(super::model_family(&eng, &rm)); if !exp_eff { eff = re; } } }
        } else if !exp_eff && eff.trim().is_empty() { eff = "high".into(); }
        return AdaptiveRoute { tier, provider: prov, model: mdl, effort: eff, reason };
    }
    let (p_prov, p_mod, p_eff) = parent_row.map(|r| (s(&r["provider"]), s(&r["model"]), s(&r["effort"]))).unwrap_or_default();
    let exp_prov = s(&spec["provider"]).trim().to_string();
    let raw_prov = if !is_unset_runtime(&exp_prov) { exp_prov.clone() } else if !p_prov.trim().is_empty() { p_prov.clone() } else { hive.engine_name().into() };
    let target_eff = match tier {
        RoutingTier::FastDeviceControl => match s(&spec["effort"]).trim().to_ascii_lowercase().as_str() {
            "low" => "low",
            e if is_unset_runtime(e) => {
                let (_, _, combined) = spec_role_kind_text(spec);
                if SIMPLE_DEVICE_LOOP_TERMS.iter().any(|t| combined.contains(t)) && !["login", "signup", "checkout", "payment", "oauth", "form", "browser_type", "credential", "multi-step"].iter().any(|c| combined.contains(c)) { "low" } else { "medium" }
            }
            _ => "medium",
        },
        RoutingTier::FastBulkScrape => match s(&spec["effort"]).trim().to_ascii_lowercase().as_str() {
            "low" => "low",
            "medium" => "medium",
            _ => if spec_role_kind_text(spec).2.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| matches!(t, "login" | "auth" | "oauth" | "session" | "normalize" | "dedup")) { "medium" } else { "low" },
        },
        _ => if p_eff.trim().eq_ignore_ascii_case("low") { "low" } else { "medium" },
    };
    let (canon_prov, eng_opt) = match hive.resolve_engine(&raw_prov) { Ok(eng) => (Hive::engine_id(&eng).into(), Some(eng)), Err(_) => (raw_prov, None) };
    let resolve_pair = |base_m: &str| eng_opt.as_ref().map(|eng| {
        hive.resolve_worker_selection(eng, base_m, target_eff).map(|(rm, re)| (canonicalize_display_model(super::model_family(eng, &rm)), re))
            .unwrap_or_else(|_| (if base_m.is_empty() { String::new() } else { canonicalize_display_model(base_m) }, super::normalize_effort(eng, target_eff, target_eff)))
    }).unwrap_or_else(|| (if base_m.is_empty() { String::new() } else { canonicalize_display_model(base_m) }, target_eff.into()));
    if let Some(fast_fam) = pick_healthy_fast_model(hive, &canon_prov) {
        let (model, effort) = resolve_pair(&fast_fam);
        let fast_reason = match tier { RoutingTier::FastDeviceControl => "interactive phone/GUI/browser control -> healthy fast catalog tier", RoutingTier::FastBulkScrape => "bulk scraping/crawling/batch extraction -> healthy fast catalog tier", RoutingTier::FastBoundedUiWrite => "simple bounded UI/CSS/copy tweak -> healthy fast catalog tier", _ => "bounded read-only/research scan -> healthy fast catalog tier" };
        return AdaptiveRoute { tier, provider: canon_prov, model, effort, reason: fast_reason };
    }
    let prov_changed = !is_unset_runtime(&exp_prov) && !p_prov.trim().is_empty() && !exp_prov.eq_ignore_ascii_case(&p_prov);
    let (model, effort) = resolve_pair(if prov_changed { "" } else { &p_mod });
    let fb_reason = match tier { RoutingTier::FastDeviceControl => "interactive phone/GUI/browser control -> medium/low effort on primary model", RoutingTier::FastBulkScrape => "bulk scraping/crawling/batch extraction -> low/medium effort on primary model", _ => "bounded read-only/research scan -> medium effort on primary model" };
    AdaptiveRoute { tier, provider: canon_prov, model, effort, reason: fb_reason }
}
pub fn rollover_ratio_pct(turn_count: u32) -> u64 { if turn_count >= EARLY_ROLLOVER_LONG_TURNS { EARLY_ROLLOVER_RATIO_LONG_PCT } else if turn_count >= EARLY_ROLLOVER_MID_TURNS { EARLY_ROLLOVER_RATIO_MID_PCT } else { EARLY_ROLLOVER_RATIO_BASE_PCT } }
pub fn rollover_token_threshold(context_window: u64, turn_count: u32) -> u64 { if context_window == 0 { EARLY_ROLLOVER_TOKEN_CEILING } else { (context_window.saturating_mul(rollover_ratio_pct(turn_count)) / 100).clamp(1, EARLY_ROLLOVER_TOKEN_CEILING) } }
pub fn default_context_window_tokens(provider: &str, model: &str) -> u64 {
    let (prov, low) = (provider.trim().to_ascii_lowercase(), model.trim().to_ascii_lowercase());
    if low.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == "1m") { return 1_000_000; }
    if prov == "antigravity" || low.contains("gemini") { return if super::router::is_antigravity_third_party_model(&low) { 200_000 } else { 1_000_000 }; }
    if prov == "claude" || ["claude", "opus", "sonnet", "haiku"].iter().any(|k| low.contains(k)) { return 200_000; }
    if prov == "codex" || low.contains("gpt") || low.contains("codex") { 400_000 } else { DEFAULT_CONTEXT_WINDOW_TOKENS }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloverDecision { pub should_rollover: bool, pub input_tokens: u64, pub context_window: u64, pub threshold_tokens: u64, pub utilization_pct: u64, pub target_ratio_pct: u64, pub turn_count: u32, pub reason: &'static str }
pub fn evaluate_context_rollover(input_tokens: u64, context_window: u64, turn_count: u32) -> RolloverDecision {
    let (target_ratio_pct, threshold_tokens) = (rollover_ratio_pct(turn_count), rollover_token_threshold(context_window, turn_count));
    let utilization_pct = if context_window > 0 { input_tokens.saturating_mul(100) / context_window } else { 0 };
    let should_rollover = input_tokens > 0 && input_tokens >= threshold_tokens;
    let reason = if !should_rollover { "within context budget" } else if context_window == 0 || context_window.saturating_mul(target_ratio_pct) / 100 > EARLY_ROLLOVER_TOKEN_CEILING { "hit early-rollover token ceiling (220k)" } else { "reached context window rollover ratio" };
    RolloverDecision { should_rollover, input_tokens, context_window, threshold_tokens, utilization_pct, target_ratio_pct, turn_count, reason }
}
pub fn should_rollover_context(input_tokens: u64, context_window: u64, turn_count: u32) -> bool { evaluate_context_rollover(input_tokens, context_window, turn_count).should_rollover }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloverHandoffState { pub task_id: i64, pub task_title: String, pub decision: RolloverDecision, pub completed_checklist: Vec<String>, pub open_checklist: Vec<String>, pub active_subagents: Vec<String>, pub recent_handoffs: Vec<String>, pub modified_files: Vec<String> }
pub fn capture_rollover_handoff_state(hive: &Hive, agent: i64, task_id: i64, decision: RolloverDecision, modified_files: Vec<String>) -> RolloverHandoffState {
    let task_title = (task_id > 0).then(|| hive.db.get("select title from tasks where id=?", crate::args!(task_id)).map(|r| s(&r["title"]))).flatten().unwrap_or_default();
    let (mut completed_checklist, mut open_checklist) = (Vec::new(), Vec::new());
    if agent > 0 {
        for r in hive.db.all("select id, status, title from tasks where agent_id=? and mode='checklist' and status!='dropped' order by id asc limit 24", crate::args!(agent)) {
            let (id, st, ttl) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]), short(s(&r["title"]).trim(), 80));
            if id > 0 && !ttl.is_empty() { if st == "done" { completed_checklist.push(format!("#{id} {ttl}")); } else { open_checklist.push(format!("#{id} [{st}] {ttl}")); } }
        }
    }
    let active_subagents = if agent > 0 { hive.session_active_subagents(agent, task_id).into_iter().filter_map(|sub| { let (id, ttl) = (sub["id"].as_i64().unwrap_or(0), short(s(&sub["title"]).trim(), 72)); (id > 0 && !ttl.is_empty()).then(|| format!("#{id} [{}] {ttl}", s(&sub["status"]))) }).take(8).collect() } else { Vec::new() };
    let mut hf_rows = hive.db.all("select from_task, kind, text from messages where kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by seen asc, id desc limit 10", crate::args!(task_id, agent));
    hf_rows.reverse();
    let recent_handoffs = hf_rows.into_iter().filter_map(|m| { let txt = short(s(&m["text"]).trim(), 320); (!txt.is_empty()).then(|| format!("[{} from #{}] {txt}", s(&m["kind"]), m["from_task"])) }).collect();
    RolloverHandoffState { task_id, task_title, decision, completed_checklist, open_checklist, active_subagents, recent_handoffs, modified_files }
}
pub fn build_rollover_handoff_prompt(state: &RolloverHandoffState) -> String {
    let d = &state.decision;
    let win = if d.context_window > 0 { format!("{}% of {}k window, ", d.utilization_pct, d.context_window / 1000) } else { String::new() };
    let mut out = format!("Context rolled over cleanly to a fresh thread at {}k tokens (threshold {}k, {win}turn {}; {}). Continue from preserved structured state without duplicating completed deliverables.", d.input_tokens / 1000, d.threshold_tokens / 1000, d.turn_count, d.reason);
    if state.task_id > 0 || !state.task_title.trim().is_empty() { out.push_str(&format!("\n- Active task: #{} {}", state.task_id, short(state.task_title.trim(), 96))); }
    for (lbl, items, lim, sep) in [("Completed checklist items (do NOT redo)", &state.completed_checklist, 12usize, "; "), ("Remaining open checklist items", &state.open_checklist, 12, "; "), ("Active/queued subagents (do NOT duplicate)", &state.active_subagents, 8, "; "), ("Modified files in progress", &state.modified_files, 16, ", ")] {
        if !items.is_empty() { out.push_str(&format!("\n- {lbl}: {}", items.iter().take(lim).cloned().collect::<Vec<_>>().join(sep))); }
    }
    if !state.recent_handoffs.is_empty() { out.push_str("\n- Preserved handoffs:"); for h in state.recent_handoffs.iter().take(8) { out.push_str(&format!("\n  - {}", short(h.trim(), 320))); } }
    out
}

fn resolve_direct_runtime_base(hive: &Hive, b: &Value, parent_row: Option<&Value>) -> (String, String, String) {
    let p_prov = parent_row.map(|r| s(&r["provider"])).unwrap_or_default();
    let p_mod = parent_row.map(|r| s(&r["model"])).unwrap_or_default();
    let p_eff = parent_row.map(|r| s(&r["effort"])).unwrap_or_default();
    let clean_arg = |raw: &str| { let t = raw.trim(); if is_unset_runtime(t) { String::new() } else { t.to_string() } };
    let (exp_prov, exp_mod, exp_eff) = (clean_arg(&s(&b["provider"])), clean_arg(&s(&b["model"])), clean_arg(&s(&b["effort"])));
    let prov_changed = !exp_prov.is_empty() && !p_prov.is_empty() && !exp_prov.eq_ignore_ascii_case(&p_prov);
    let provider = if !exp_prov.is_empty() { exp_prov } else { p_prov };
    let raw_model = if !exp_mod.is_empty() { exp_mod.clone() } else if prov_changed { String::new() } else { p_mod.clone() };
    let mod_overridden = !exp_mod.is_empty() && !exp_mod.eq_ignore_ascii_case(&p_mod);
    let inline_eff = if exp_eff.is_empty() { extract_inline_effort(&raw_model).unwrap_or("").to_string() } else { String::new() };
    let raw_effort = if !exp_eff.is_empty() { exp_eff } else if !inline_eff.is_empty() { inline_eff } else if prov_changed || mod_overridden { "medium".into() } else { p_eff };
    let Ok(eng) = hive.resolve_engine(&provider) else {
        let fallback_m = if raw_model.is_empty() { String::new() } else { canonicalize_display_model(&raw_model) };
        return (provider, fallback_m, raw_effort);
    };
    let canon_prov = if provider.is_empty() { String::new() } else { Hive::engine_id(&eng).to_string() };
    if raw_model.is_empty() && raw_effort.trim().is_empty() { return (canon_prov, String::new(), String::new()); }
    match hive.resolve_worker_selection(&eng, &raw_model, &raw_effort) {
        Ok((rm, re)) => {
            let stored_m = if raw_model.is_empty() {
                String::new()
            } else {
                canonicalize_display_model(super::model_family(&eng, &rm))
            };
            (canon_prov, stored_m, if raw_effort.trim().is_empty() { String::new() } else { re })
        }
        Err(_) => {
            let fallback_m = if raw_model.is_empty() { String::new() } else { canonicalize_display_model(&raw_model) };
            (canon_prov, fallback_m, super::normalize_effort(&eng, &raw_effort, ""))
        }
    }
}

/// Resolves (provider, model, effort) for a new direct session or child subagent.
/// Preserves parent inheritance when omitted, routes strictly bounded read-only/research/triage
/// subagent scans to a healthy fast tier when no explicit override is set,
/// avoids inheriting incompatible models on provider switch, normalizes display names to
/// canonical slugs, and defaults effort to inline suffix or "medium" when a different model is chosen.
pub(crate) fn resolve_direct_runtime(hive: &Hive, b: &Value, parent_row: Option<&Value>) -> (String, String, String) {
    if parent_row.is_some() && matches!(classify_routing_tier(b, true), RoutingTier::FastReadOnlyScan | RoutingTier::FastDeviceControl | RoutingTier::FastBulkScrape) {
        let route = select_adaptive_route(hive, b, parent_row, true);
        return (route.provider, route.model, route.effort);
    }
    resolve_direct_runtime_base(hive, b, parent_row)
}

/// Steps up a subagent running a fast/lighter model or low/medium effort by one capability/effort tier
/// when `same_twice` triggers (`gate_rejections == 2`), staying within healthy live-catalog models.
pub(crate) fn step_up_subagent_tier(hive: &Hive, cur_prov: &str, cur_model: &str, cur_effort: &str) -> Option<(String, String, String)> {
    let cur_fast = is_fast_tier_model(cur_model);
    let eff_low = cur_effort.trim().to_ascii_lowercase();
    let next_effort = match eff_low.as_str() { "" | "none" | "minimal" | "low" => "medium", "medium" => "high", _ => "" };
    if !cur_fast && next_effort.is_empty() { return None; }
    let target_eff = if !next_effort.is_empty() { next_effort.to_string() } else { eff_low };
    if !cur_fast { return Some((cur_prov.to_string(), cur_model.to_string(), target_eff)); }
    let (quotas, db_drops, quarantined) = (crate::hive::quotas::provider_quotas(hive, false), super::router::recent_db_quota_drops(hive), super::router::quarantined_models_7d(hive));
    let cur_fam = canonicalize_display_model(strip_effort_suffix(cur_model)).to_ascii_lowercase();
    let mut seen = Vec::<String>::new();
    let mut best: Option<(u8, usize, String)> = None;
    for (idx, raw) in hive.provider_models(cur_prov).into_iter().enumerate() {
        let fam = canonicalize_display_model(if cur_prov.eq_ignore_ascii_case("antigravity") { strip_effort_suffix(&raw) } else { raw.as_str() });
        let fl = fam.to_ascii_lowercase();
        if fam.is_empty() || fl == cur_fam || fl.contains("orchestrator") || is_fast_tier_model(&fam) || seen.contains(&fl) { continue; }
        seen.push(fl.clone());
        if quarantined.contains(&(cur_prov.to_ascii_lowercase(), fl.clone())) { continue; }
        let q_pen = match scoped_model_quota_status(hive, cur_prov, &fam, &quotas, &db_drops) {
            super::router::ModelQuotaState::Exhausted { .. } => continue,
            super::router::ModelQuotaState::LowQuota { .. } => 10u8,
            super::router::ModelQuotaState::Healthy { .. } => 0u8,
        };
        let tier_rank = if fl.contains("carbon") || fl.contains("sonnet") { 0u8 } else if fl.contains("neon") || fl.contains("opus") || fl.contains("pro") { 1 } else { 2 };
        let cand = (q_pen + tier_rank, idx, fam);
        if best.as_ref().is_none_or(|b| (cand.0, cand.1) < (b.0, b.1)) { best = Some(cand); }
    }
    if let Some((_, _, fam)) = best { return Some((cur_prov.to_string(), fam, target_eff)); }
    if let Some((fp, fm, fe)) = super::router::pick_best_failover_target(hive, cur_prov, cur_model, &target_eff) {
        if !is_fast_tier_model(&fm) { return Some((fp, fm, fe)); }
    }
    if let Ok(eng) = hive.resolve_engine(cur_prov) {
        let (dm, de) = Hive::default_for_engine(&eng);
        let dfam = canonicalize_display_model(super::model_family(&eng, dm));
        if !dfam.is_empty() && !dfam.eq_ignore_ascii_case(&cur_fam) && !is_fast_tier_model(&dfam) {
            return Some((cur_prov.to_string(), dfam, if target_eff.is_empty() { de.to_string() } else { target_eff }));
        }
    }
    (!next_effort.is_empty()).then(|| (cur_prov.to_string(), cur_model.to_string(), target_eff))
}

pub(crate) fn reconfigure_subagent(hive: &std::sync::Arc<Hive>, to_tid: i64, a: &Value) -> Result<Value, String> {
    let mut cfg = serde_json::json!({"resume": a["resume"].as_bool().unwrap_or(true)});
    let cur = hive.db.get("select provider, model, effort from tasks where id=?", crate::args!(to_tid));
    let has_any = ["provider", "model", "effort"].iter().any(|k| !s(&a[*k]).trim().is_empty());
    if has_any {
        let (prov, mdl, eff) = resolve_direct_runtime(hive, a, cur.as_ref());
        if !s(&a["provider"]).trim().is_empty() && !prov.is_empty() { cfg["provider"] = serde_json::json!(prov); }
        if !s(&a["model"]).trim().is_empty() && !mdl.is_empty() { cfg["model"] = serde_json::json!(mdl); }
        if (!s(&a["effort"]).trim().is_empty() || extract_inline_effort(&s(&a["model"])).is_some()) && !eff.is_empty() {
            cfg["effort"] = serde_json::json!(eff);
        }
    }
    hive.update_task_config(to_tid, &cfg)
}

/// Automatically escalates a subagent running a fast/lighter model or low/medium effort
/// on its 2nd consecutive same-gate rejection (`same_twice`) and returns a log/prompt note.
pub(crate) fn escalate_subagent_on_double_rejection(hive: &std::sync::Arc<Hive>, agent: i64, task: i64, tag: &str) -> String {
    let Some(tr) = hive.db.get("select t.provider, t.model, t.effort, coalesce(a.kind,'') as akind, coalesce(a.model,'') as amod, coalesce(a.effort,'') as aeff from tasks t left join agents a on a.id=t.agent_id where t.id=?", crate::args!(task)) else { return String::new(); };
    let cur_p = { let p = s(&tr["provider"]); if !p.trim().is_empty() { p } else { s(&tr["akind"]) } };
    let cur_m = { let m = s(&tr["model"]); if !m.trim().is_empty() { m } else { s(&tr["amod"]) } };
    let cur_e = { let e = s(&tr["effort"]); if !e.trim().is_empty() { e } else { s(&tr["aeff"]) } };
    let Some((np, nm, ne)) = step_up_subagent_tier(hive, &cur_p, &cur_m, &cur_e) else { return String::new(); };
    let Ok(res) = reconfigure_subagent(hive, task, &serde_json::json!({"provider": np, "model": nm, "effort": ne, "resume": false})) else { return String::new(); };
    let note = format!("Auto-escalated subagent #{task} tier from {cur_m}/{cur_e} to {}/{} after 2nd same-gate rejection ({tag}).", s(&res["model"]), s(&res["effort"]));
    hive.log(agent, task, 0, "hive", &note);
    format!("[{note}]\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use serde_json::json;

    #[test]
    fn matches_live_catalog_shorthands_and_preserves_unknown_pinned_models() {
        let agy = vec![
            "gemini-4-neon-xhigh".into(),
            "gemini-4-neon-medium".into(),
            "gemini-4-carbon-high".into(),
            "gemini-4-carbon-medium".into(),
            "gemini-helium-low".into(),
            "gemini-helium-medium".into(),
            "gemini-helium-high".into(),
            "gemini-pro-orchestrator-neon".into(),
            "claude-sonnet-5-5-medium".into(),
            "claude-opus-5-5-high".into(),
        ];
        assert_eq!(match_catalog_model("antigravity", &agy, "gemini-helium", "low").as_deref(), Some("gemini-helium-low"));
        assert_eq!(match_catalog_model("antigravity", &agy, "gemini-4-helium", "medium").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium", "low").as_deref(), Some("gemini-helium-low"));
        assert_eq!(match_catalog_model("antigravity", &agy, "helium", "medium").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "neon", "medium").as_deref(), Some("gemini-4-neon-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "sonnet", "medium").as_deref(), Some("claude-sonnet-5-5-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "pinned-version", "low"), None);
        assert_eq!(extract_inline_effort("gemini-helium-low"), Some("low"));
        assert_eq!(extract_inline_effort("Gemini Helium (Medium)"), Some("medium"));
        assert_eq!(extract_inline_effort("Gemini 4 Neon (XHigh)"), Some("xhigh"));
        assert_eq!(extract_inline_effort("Gemini Carbon (High)"), Some("high"));
        assert_eq!(extract_inline_effort("Claude Sonnet 4.5 (Medium)"), Some("medium"));

        // Display names normalize to canonical catalog slugs and respect blank/matching/explicit effort.
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "medium").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "high").as_deref(), Some("gemini-helium-high"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini 4 Neon (XHigh)", "").as_deref(), Some("gemini-4-neon-xhigh"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Carbon (High)", "").as_deref(), Some("gemini-4-carbon-high"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Claude Sonnet 4.5 (Medium)", "").as_deref(), Some("claude-sonnet-5-5-medium"));
        let agy_with_45 = vec!["claude-sonnet-4-5-medium".into(), "claude-sonnet-5-5-medium".into()];
        assert_eq!(match_catalog_model("antigravity", &agy_with_45, "Claude Sonnet 4.5 (Medium)", "").as_deref(), Some("claude-sonnet-4-5-medium"));
        // Even with an empty catalog, Antigravity display names slugify instead of leaking spaces/parentheses.
        assert_eq!(match_catalog_model("antigravity", &[], "Gemini Helium (Medium)", "").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(canonicalize_display_model("Gemini Helium (Medium)"), "gemini-helium");
        assert_eq!(canonicalize_display_model("Gemini 4 Neon (XHigh)"), "gemini-4-neon");
        assert_eq!(canonicalize_display_model("Claude Sonnet 4.5 (Medium)"), "claude-sonnet-4-5");
        assert_eq!(canonicalize_display_model("gemini-helium"), "gemini-helium");
    }

    #[test]
    fn resolves_direct_runtime_display_names_without_leaking_parent_effort_or_parens() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&[
            "gemini-4-neon-xhigh", "gemini-4-neon-medium",
            "gemini-4-carbon-high", "gemini-4-carbon-medium",
            "gemini-helium-low", "gemini-helium-medium", "gemini-helium-high",
            "claude-sonnet-5-5-medium",
        ]);
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"});
        // Omitting effort with a display name extracts inline effort instead of inheriting parent's xhigh.
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"model": "Gemini Helium (Medium)"}), Some(&parent)),
            ("antigravity".into(), "gemini-helium".into(), "medium".into())
        );
        // Explicit provider/model/effort with display names normalize to canonical family slugs.
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Gemini 4 Neon (XHigh)", "effort": "xhigh"}), Some(&parent)),
            ("antigravity".into(), "gemini-4-neon".into(), "xhigh".into())
        );
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Gemini Carbon (High)", "effort": "high"}), Some(&parent)),
            ("antigravity".into(), "gemini-4-carbon".into(), "high".into())
        );
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Claude Sonnet 4.5 (Medium)", "effort": "medium"}), Some(&parent)),
            ("antigravity".into(), "claude-sonnet-5-5".into(), "medium".into())
        );
        // Guidance states provider/model/effort are required and lists live canonical slugs.
        let guidance = build_runtime_model_guidance(&hive, &parent, false);
        assert!(guidance.contains("REQUIRED") && guidance.contains("spawn_subagent(title, prompt, provider, model, effort)"));
        assert!(guidance.contains("gemini-helium") && guidance.contains("gemini-4-carbon") && guidance.contains("gemini-4-neon"));
        // Missing runtime error lists missing fields and live catalog.
        let err = missing_subagent_runtime_error(&hive, "antigravity", &["model", "effort"]);
        assert!(err.contains("missing: model, effort") && err.contains("antigravity:") && err.contains("gemini-helium"));
    }

    #[test]
    fn quota_annotations_db_drops_and_scorecard_wire_into_lead_orchestrator_and_manager() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&[
            "claude-opus-5-5-high",
            "gemini-4-neon-high",
            "gemini-4-carbon-medium",
            "gemini-helium-low",
        ]);
        let ts = crate::db::now();
        // 1. Live quota snapshot with low-quota (<15%) Gemini Flash/Helium bucket + healthy Gemini Pro/Neon bucket.
        let _ = crate::ops::put_object(&hive, &json!({
            "kind": "quota_snapshot",
            "scope": "",
            "status": "open",
            "title": "Quota snapshot",
            "data": {
                "providers": {
                    "antigravity": {
                        "available": true,
                        "buckets": [
                            {"group": "Gemini", "id": "gemini-pro", "label": "Gemini Pro", "remaining_pct": 85, "reset_time": "6h"},
                            {"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 10, "reset_time": "2h"}
                        ]
                    },
                    "codex": {
                        "available": true,
                        "buckets": [
                            {"group": "Codex", "id": "codex-primary", "label": "Codex Primary (5h)", "remaining_pct": 0, "reset_time": "4h"}
                        ]
                    }
                }
            }
        }));
        // 2. Recent DB quota drop on Antigravity third-party model (even though quota snapshot omits a Claude bucket!).
        hive.db.run(
            "insert into tasks(title,quote,status,needs_is_error,why,provider,model,mode,at,updated) values('Sub A','q','dropped',1,'Third-party quota reached. Please switch to Gemini models. Resets in 143h10m51s.','antigravity','claude-opus-5-5','direct',?,?)",
            crate::args!(ts - 60_000, ts - 60_000),
        );
        // 3. 14-day empirical scorecard runs for gemini-4-neon (3/3 done, ~5m median).
        for i in 0..3 {
            hive.db.run(
                "insert into tasks(title,quote,status,provider,model,mode,active_ms,at,updated) values(?,'q','done','antigravity','gemini-4-neon','direct',300000,?,?)",
                crate::args!(format!("Run {i}"), ts - 3_600_000, ts - 1_000_000 + i),
            );
        }

        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
        let guidance = build_runtime_model_guidance(&hive, &parent, false);
        assert!(guidance.contains("claude-opus-5-5") && guidance.contains("EXHAUSTED (resets in"), "expected EXHAUSTED tag on claude-opus-5-5:\n{guidance}");
        assert!(guidance.contains("gemini-helium") && guidance.contains("LOW QUOTA (<15%: 10%"), "expected LOW QUOTA tag on gemini-helium:\n{guidance}");
        assert!(guidance.contains("gemini-4-neon") && guidance.contains("100% done/3") && guidance.contains("5m med"), "expected 14d scorecard on gemini-4-neon:\n{guidance}");
        assert!(!guidance.contains("gemini-4-neon [high] (EXHAUSTED"), "gemini-4-neon must stay healthy when only third-party quota dropped:\n{guidance}");

        // 4. Live quota & scorecard summary surfaces exhausted/low-quota buckets and 14d scorecard cleanly.
        let summary = build_quota_and_scorecard_summary(&hive);
        assert!(summary.contains("Live provider/model quotas & 14-day empirical scorecard") && summary.contains("EXHAUSTED") && summary.contains("LOW QUOTA (<15%") && summary.contains("100% done/3"), "quota summary missing expected fields:\n{summary}");

        // 5. Failover automatically excludes exhausted claude-opus-5-5 and low-quota gemini-helium in favor of healthy gemini-4-neon.
        let next = crate::hive::router::pick_best_failover_target(&hive, "antigravity", "claude-opus-5-5", "high").unwrap();
        assert_eq!(next, ("antigravity".into(), "gemini-4-neon".into(), "high".into()));
    }

    #[test]
    fn adaptive_routing_routes_bounded_readonly_scans_to_healthy_fast_tier() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-high", "gemini-4-neon-medium", "gemini-4-carbon-high", "gemini-helium-low", "gemini-helium-medium", "claude-haiku-4-5-medium"]);
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"});
        assert!(is_fast_tier_model("gemini-helium-medium") && is_fast_tier_model("claude-haiku-4-5") && is_fast_tier_model("gpt-5-mini") && !is_fast_tier_model("gemini-4-neon-xhigh") && !is_fast_tier_model("claude-opus-5-5") && !is_fast_tier_model("gemini-pro-orchestrator-neon"));
        assert_eq!(pick_fast_catalog_model("antigravity", &["claude-haiku-4-5-medium".to_string(), "gemini-4-neon-xhigh".to_string(), "gemini-helium-medium".to_string()]).as_deref(), Some("gemini-helium"));
        assert_eq!(pick_fast_catalog_model("codex", &["gpt-6.1-sol".to_string(), "gpt-5-nano".to_string(), "gpt-5-mini".to_string()]).as_deref(), Some("gpt-5-mini"));
        for spec in [
            json!({"read_only": true, "title": "Scan config layout", "prompt": "List Cargo.toml paths", "writes": []}),
            json!({"role": "research", "title": "Lookup callers", "prompt": "Read source code to list callers of resolve_direct_runtime"}),
            json!({"kind": "triage", "title": "Categorize inbox", "prompt": "Group unread threads by topic", "writes": "[]"}),
            json!({"kind": "audit", "title": "Inventory plugins", "prompt": "Scan installed plugin directories and summarize versions"}),
        ] {
            let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
            assert_eq!((r.tier, r.provider.as_str(), r.model.as_str(), r.effort.as_str()), (RoutingTier::FastReadOnlyScan, "antigravity", "gemini-helium", "medium"), "spec={spec}");
            assert_eq!(resolve_direct_runtime(&hive, &spec, Some(&parent)), ("antigravity".into(), "gemini-helium".into(), "medium".into()));
        }
        for (is_sub, spec) in [
            (false, json!({"read_only": true, "role": "research", "title": "Scan repo", "prompt": "List files"})),
            (true, json!({"read_only": true, "title": "Scan repo", "model": "gemini-4-neon", "effort": "xhigh"})),
            (true, json!({"role": "research", "title": "Scan repo", "effort": "high"})),
            (true, json!({"role": "research", "title": "Scan repo", "owner_override": true})),
            (true, json!({"role": "research", "title": "Scan repo", "writes": ["README.md"]})),
            (true, json!({"role": "research", "read_only": false, "title": "Scan repo"})),
            (true, json!({"role": "subagent", "title": "Scan repo", "prompt": "List files"})),
            (true, json!({"read_only": true, "title": "Implement router", "prompt": "Edit model_routing.rs"})),
            (true, json!({"role": "research", "title": "Architecture design", "prompt": "Design lock protocol"})),
            (true, json!({"read_only": true, "title": "Verify build", "prompt": "Run cargo test and verify zero regressions"})),
            (true, json!({"read_only": true, "title": "Code review", "prompt": "Review runner.rs diff for correctness"})),
            (true, json!({"role": "research", "title": "Debug crash", "prompt": "Find root cause of token bloat"})),
            (true, json!({"kind": "audit", "title": "Security audit", "prompt": "Check auth handler for vulnerabilities"})),
        ] {
            let r = select_adaptive_route(&hive, &spec, Some(&parent), is_sub);
            assert_eq!((r.tier, r.model.as_str()), (RoutingTier::FullRigor, "gemini-4-neon"), "must keep FullRigor for is_sub={is_sub} spec={spec}");
        }
        let _ = crate::ops::put_object(&hive, &json!({"kind": "quota_snapshot", "scope": "", "status": "open", "title": "Q", "data": {"providers": {"antigravity": {"available": true, "buckets": [{"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 8, "reset_time": "2h"}, {"group": "Claude", "id": "claude", "label": "Claude", "remaining_pct": 0, "reset_time": "4h"}]}}}}));
        let fb = select_adaptive_route(&hive, &json!({"read_only": true, "title": "Lookup endpoints"}), Some(&parent), true);
        let ch = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Claude { cmd: String::new(), env: vec![] }, String::new(), String::new());
        ch.model_cache.lock().unwrap().insert("claude".into(), (std::time::Instant::now(), vec!["claude-opus-5-5".into(), "claude-haiku-4-5".into()], std::collections::HashMap::new()));
        let cr = select_adaptive_route(&ch, &json!({"role": "lookup", "title": "List routes"}), Some(&json!({"provider": "claude", "model": "claude-opus-5-5", "effort": "high"})), true);
        let xh = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let xr = select_adaptive_route(&xh, &json!({"role": "triage", "title": "Group logs"}), Some(&json!({"provider": "codex", "model": "gpt-6.1-sol", "effort": "high"})), true);
        let top = select_adaptive_route(&xh, &json!({"title": "Implement parser", "prompt": "Edit lib.rs"}), None, false);
        assert_eq!((fb.model.as_str(), fb.effort.as_str(), cr.model.as_str(), cr.effort.as_str(), xr.model.as_str(), xr.effort.as_str(), top.tier, top.effort.as_str()), ("gemini-4-neon", "medium", "claude-haiku-4-5", "medium", "gpt-6.1-sol", "medium", RoutingTier::FullRigor, "high"));
    }

    #[test]
    fn early_rollover_thresholds_prevent_bloat_and_preserve_structured_handoff_state() {
        assert_eq!((rollover_ratio_pct(0), rollover_ratio_pct(6), rollover_ratio_pct(12)), (55, 50, 45));
        assert_eq!((rollover_token_threshold(400_000, 1), rollover_token_threshold(400_000, 6), rollover_token_threshold(400_000, 12), rollover_token_threshold(1_000_000, 1), rollover_token_threshold(0, 1)), (220_000, 200_000, 180_000, 220_000, 220_000));
        assert!(!should_rollover_context(0, 400_000, 15) && !should_rollover_context(0, 0, 0) && should_rollover_context(u64::MAX, 1_000_000, 20) && !should_rollover_context(109_999, 200_000, 2) && should_rollover_context(110_000, 200_000, 2) && !should_rollover_context(99_999, 200_000, 6) && should_rollover_context(100_000, 200_000, 6));
        assert!(!should_rollover_context(89_999, 200_000, 12) && should_rollover_context(90_000, 200_000, 12) && !should_rollover_context(219_999, 1_000_000, 3) && should_rollover_context(220_000, 1_000_000, 3) && should_rollover_context(1_958_000, 1_000_000, 10));
        assert_eq!((default_context_window_tokens("antigravity", "gemini-4-neon"), default_context_window_tokens("antigravity", "claude-opus-5-5"), default_context_window_tokens("claude", "claude-opus-5-5-1m"), default_context_window_tokens("codex", "gpt-6.1-sol")), (1_000_000, 200_000, 1_000_000, 400_000));
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let ts = crate::db::now();
        let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Ship adaptive routing','{}','direct')", crate::args!(ts));
        let aid = hive.db.run("insert into agents(kind,role,name,status,at,updated) values('antigravity','worker','lead','working',?,?)", crate::args!(ts, ts));
        let root_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Ship adaptive routing','Ship adaptive routing','working',?,'direct',?,?)", crate::args!(req_id, aid, ts, ts));
        hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Add fast router','q','done',?,'checklist',?,?)", crate::args!(req_id, aid, ts, ts));
        hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Add rollover helper','q','working',?,'checklist',?,?)", crate::args!(req_id, aid, ts, ts));
        hive.db.run("insert into messages(at,from_task,to_agent,to_task,kind,text,seen) values(?,?,?,?,'fact','Verified 220k ceiling stops 1958k bloat',0)", crate::args!(ts, root_tid, aid, root_tid));
        let dec = evaluate_context_rollover(235_000, 1_000_000, 8);
        assert!(dec.should_rollover && dec.threshold_tokens == 220_000 && dec.utilization_pct == 23);
        let prompt = build_rollover_handoff_prompt(&capture_rollover_handoff_state(&hive, aid, root_tid, dec, vec!["cloud/server/hive/model_routing.rs".into()]));
        assert!(prompt.contains("235k tokens") && prompt.contains("threshold 220k") && prompt.contains("Add fast router") && prompt.contains("Add rollover helper") && prompt.contains("cloud/server/hive/model_routing.rs") && prompt.contains("Verified 220k ceiling stops 1958k bloat"));
    }

    #[test]
    fn fast_device_control_routes_phone_and_gui_subagents_to_healthy_fast_model() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-high", "gemini-4-carbon-high", "gemini-helium-low", "gemini-helium-medium", "gemini-helium-high"]);
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
        // 1. validate_subagent_runtime allows "auto" for model/effort cleanly.
        assert!(validate_subagent_runtime(&hive, 0, &json!({"provider": "antigravity", "model": "auto", "effort": "auto"})).is_ok());
        assert!(validate_subagent_runtime(&hive, 0, &json!({"provider": "antigravity", "model": "", "effort": "auto"})).is_err());
        // 2. Interactive phone/GUI subagents route to FastDeviceControl even with device:* / account:* writes, mode='write', or inherited neon/high.
        for (spec, exp_eff) in [
            (json!({"title": "Record iPhone flow", "prompt": "Use phone_open_app, phone_screenshot, phone_input to tap onboarding and record video", "mode": "write", "writes": ["device:iphone", "account:alpha-app"], "model": "gemini-4-neon", "effort": "high"}), "medium"),
            (json!({"title": "iPhone screen tap loop", "prompt": "Tap through feed with phone_screenshot and screen recording", "model": "auto", "effort": "auto"}), "low"),
            (json!({"title": "Desktop GUI clicker", "prompt": "Use mac_input and browser_click + browser_type to submit portal form", "mode": "write", "model": "gemini-4-neon", "effort": "xhigh"}), "medium"),
        ] {
            let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
            assert_eq!((r.tier, r.provider.as_str(), r.model.as_str(), r.effort.as_str()), (RoutingTier::FastDeviceControl, "antigravity", "gemini-helium", exp_eff), "spec={spec}");
            assert_eq!(resolve_direct_runtime(&hive, &spec, Some(&parent)), ("antigravity".into(), "gemini-helium".into(), exp_eff.into()));
        }
        // 3. Coding/architecture/compiler tasks mentioning phone/GUI or preserve_rigor=true stay FullRigor.
        for spec in [
            json!({"title": "Fix phone_screenshot Rust handler", "prompt": "Edit cloud/server/hive/tools.rs to fix phone_screenshot", "writes": ["cloud/server/hive/tools.rs"], "model": "gemini-4-neon", "effort": "high"}),
            json!({"title": "Compiler backend fix", "prompt": "Fix Rust compiler error in iphone bridge.rs", "model": "gemini-4-neon", "effort": "high"}),
            json!({"title": "Record iPhone flow", "prompt": "Use phone_screenshot and tap", "model": "gemini-4-neon", "effort": "xhigh", "preserve_rigor": true}),
        ] {
            let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
            assert_eq!((r.tier, r.model.as_str()), (RoutingTier::FullRigor, "gemini-4-neon"), "must keep FullRigor for {spec}");
        }
        // 4. Guidance mentions phone-control / GUI automation -> healthy fast models.
        let guidance = build_runtime_model_guidance(&hive, &parent, false);
        assert!(guidance.contains("Phone-control") && guidance.contains("gemini-helium"));
    }

    #[test]
    fn antigravity_3p_weekly_zero_never_taints_healthy_gemini_models_or_prompt_catalog() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&[
            "gemini-4-neon-high",
            "gemini-4-carbon-medium",
            "gemini-helium-low",
            "claude-opus-5-5-high",
            "gpt-5-high",
            "o3",
            "o4-mini",
        ]);
        let _ = crate::ops::put_object(&hive, &json!({
            "kind": "quota_snapshot",
            "scope": "",
            "status": "open",
            "title": "Quota snapshot",
            "data": {
                "providers": {
                    "antigravity": {
                        "available": true,
                        "buckets": [
                            {"group": "Gemini", "id": "gemini-weekly", "label": "Gemini Weekly", "remaining_pct": 58, "reset_time": "3d"},
                            {"group": "Gemini", "id": "gemini-5h", "label": "Gemini 5h", "remaining_pct": 25, "reset_time": "2h"},
                            {"group": "Claude and GPT", "id": "3p-weekly", "label": "Claude and GPT Weekly", "description": "Third-party provider Pro quota", "remaining_pct": 0, "reset_time": "4d"}
                        ]
                    }
                }
            }
        }));
        let quotas = crate::api::provider_quotas(&hive, false);
        let drops = super::super::router::recent_db_quota_drops(&hive);
        for gem in ["gemini-4-neon", "gemini-4-carbon", "gemini-helium"] {
            assert_eq!(scoped_model_quota_status(&hive, "antigravity", gem, &quotas, &drops), super::super::router::ModelQuotaState::Healthy { remaining_pct: Some(25) }, "healthy Gemini model {gem} must not be tainted by 3p-weekly");
        }
        for tp in ["claude-opus-5-5", "gpt-5", "o3", "o4-mini"] {
            assert!(matches!(scoped_model_quota_status(&hive, "antigravity", tp, &quotas, &drops), super::super::router::ModelQuotaState::Exhausted { ref reset_hint, .. } if reset_hint == "4d"), "3P model {tp} must match 3p-weekly 0% bucket");
        }
        // Even a bare `id: "3p-weekly"` bucket without "Claude"/"GPT" words stays strictly scoped to 3P models.
        let bare_3p = json!({"providers": {"antigravity": {"available": true, "buckets": [{"id": "gemini-weekly", "remaining_pct": 58}, {"id": "3p-weekly", "label": "3p-weekly", "remaining_pct": 0, "reset_time": "4d"}]}}});
        assert_eq!(scoped_model_quota_status(&hive, "antigravity", "gemini-4-neon", &bare_3p, &drops), super::super::router::ModelQuotaState::Healthy { remaining_pct: Some(58) });
        assert!(matches!(scoped_model_quota_status(&hive, "antigravity", "claude-opus-5-5", &bare_3p, &drops), super::super::router::ModelQuotaState::Exhausted { .. }));

        // Prompt runtime model catalog keeps native Gemini models healthy while tagging 3P models EXHAUSTED.
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
        let guidance = build_runtime_model_guidance(&hive, &parent, false);
        assert!(guidance.contains("gemini-4-neon [high] (25% quota)"), "expected healthy 25% quota on gemini-4-neon:\n{guidance}");
        assert!(guidance.contains("gemini-helium [low] (25% quota)"), "expected healthy 25% quota on gemini-helium:\n{guidance}");
        assert!(!guidance.contains("gemini-4-neon [high] (EXHAUSTED") && !guidance.contains("gemini-helium [low] (EXHAUSTED"), "Gemini must never be marked EXHAUSTED by 3p-weekly:\n{guidance}");
        assert!(guidance.contains("claude-opus-5-5 [high] (EXHAUSTED (resets in 4d))") && guidance.contains("gpt-5 [high] (EXHAUSTED (resets in 4d))"), "3P models must be tagged EXHAUSTED:\n{guidance}");
        // Fast-tier routing still picks healthy gemini-helium!
        let fast = select_adaptive_route(&hive, &json!({"read_only": true, "title": "Scan files"}), Some(&parent), true);
        assert_eq!((fast.provider.as_str(), fast.model.as_str()), ("antigravity", "gemini-helium"));
    }

    #[test]
    fn dynamic_fast_verifier_selection_and_bulk_scrape_routing() {
        let (agy, cl, cx) = (Engine::Antigravity { cmd: String::new(), env: vec![] }, Engine::Claude { cmd: String::new(), env: vec![] }, Engine::Codex { cmd: String::new(), env: vec![] });
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, agy.clone(), String::new(), String::new());
        hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-high", "gemini-4-neon-medium", "gemini-helium-low", "gemini-helium-medium"]);
        let ch = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, cl.clone(), String::new(), String::new());
        ch.model_cache.lock().unwrap().insert("claude".into(), (std::time::Instant::now(), vec!["claude-opus-5-5".into(), "claude-haiku-4-5".into()], std::collections::HashMap::new()));
        let xh = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, cx.clone(), String::new(), String::new());
        xh.model_cache.lock().unwrap().insert("codex".into(), (std::time::Instant::now(), vec!["model-alpha".into(), "model-fast".into()], std::collections::HashMap::new()));
        assert_eq!((select_fast_verifier_model(&hive, &agy, "low").unwrap(), select_fast_verifier_model(&ch, &cl, "low").unwrap(), select_fast_verifier_model(&xh, &cx, "low").unwrap()), (("gemini-helium-low".into(), "low".into()), ("claude-haiku-4-5".into(), "low".into()), ("model-fast".into(), "low".into())));
        let g = build_runtime_model_guidance(&xh, &json!({"provider": "codex", "model": "model-alpha", "effort": "high"}), false);
        assert!(!g.contains("gemini-helium") && !g.contains("neon") && !g.contains("haiku") && g.contains("bulk web scraping"), "got: {g}");
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
        for (spec, exp_eff) in [(json!({"title": "Bulk scrape directory", "prompt": "Scrape 200 listings from https://example.com/list.html and write to data/listings.json", "mode": "write", "writes": ["data/listings.json", "data/listings.csv"], "model": "gemini-4-neon", "effort": "high"}), "low"), (json!({"title": "Crawl docs pages", "prompt": "Crawl all pages on https://docs.example.org and batch extract tables into out/faqs.jsonl", "writes": ["out/faqs.jsonl"], "model": "auto", "effort": "auto"}), "low"), (json!({"title": "Batch extract vendor prices", "prompt": "Batch extract pricing records with auth login session and normalize output into prices.csv", "writes": ["prices.csv"], "model": "gemini-4-neon", "effort": "high"}), "medium")] {
            let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
            assert!(is_bulk_scrape_intent(&spec) && (r.tier, r.model.as_str(), r.effort.as_str()) == (RoutingTier::FastBulkScrape, "gemini-helium", exp_eff) && resolve_direct_runtime(&hive, &spec, Some(&parent)) == ("antigravity".into(), "gemini-helium".into(), exp_eff.into()));
        }
        for (is_sub, spec) in [(false, json!({"title": "Bulk scrape directory", "prompt": "Scrape 200 listings to listings.json", "writes": ["listings.json"]})), (true, json!({"title": "Bulk scrape directory", "prompt": "Scrape 200 listings to listings.json", "writes": ["listings.json"], "model": "gemini-4-neon", "effort": "high", "preserve_rigor": true})), (true, json!({"title": "Implement web scraper", "prompt": "Write a Python scraper in src/scraper.py", "writes": ["src/scraper.py"], "model": "gemini-4-neon", "effort": "high"})), (true, json!({"title": "Fix crawler bug", "prompt": "Fix pagination timeout in cloud/server/crawler.rs", "writes": ["cloud/server/crawler.rs"], "model": "gemini-4-neon", "effort": "high"})), (true, json!({"title": "Scrape deps", "prompt": "Scrape registry versions into package.json", "writes": ["package.json"], "model": "gemini-4-neon", "effort": "high"}))] {
            let r = select_adaptive_route(&hive, &spec, Some(&parent), is_sub);
            assert_eq!((r.tier, r.model.as_str()), (RoutingTier::FullRigor, "gemini-4-neon"), "must keep FullRigor for {spec}");
        }
        let _ = crate::ops::put_object(&hive, &json!({"kind": "quota_snapshot", "scope": "", "status": "open", "title": "Q", "data": {"providers": {"antigravity": {"available": true, "buckets": [{"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 0, "reset_time": "2h"}]}}}}));
        assert_eq!(select_fast_verifier_model(&hive, &agy, "low").unwrap().0, "gemini-4-neon-medium");
    }
}
