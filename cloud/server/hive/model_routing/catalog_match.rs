//! Live-catalog model name matching, display-name canonicalization, and inline effort extraction.
use super::super::{resolve_agy_model, strip_effort_suffix};

const EFFORT_WORDS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "fast", "deep"];
const VENDOR_FILLER: &[&str] = &["google", "anthropic", "openai"];
const INLINE_EFFORTS: &[(&str, &str)] = &[
    ("-xhigh", "xhigh"), ("(xhigh)", "xhigh"), (" xhigh", "xhigh"), ("-high", "high"), ("(high)", "high"), (" high", "high"),
    ("-medium", "medium"), ("(medium)", "medium"), (" medium", "medium"), ("-low", "low"), ("(low)", "low"), (" low", "low"),
    ("-max", "max"), ("(max)", "max"), (" max", "max"), ("-ultra", "ultra"), ("(ultra)", "ultra"), (" ultra", "ultra"),
    ("-minimal", "minimal"), ("(minimal)", "minimal"), (" minimal", "minimal"), ("-none", "none"), ("(none)", "none"), (" none", "none"),
];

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
