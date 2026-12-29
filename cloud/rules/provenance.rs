//! Structural rule provenance grounding (verbatim owner quotes & external reference attribution)
//! and slash-separated namespace grouping (e.g. `design/disclosures`).
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedProvenance {
    pub source_kind: String,
    pub source_url: String,
    pub source_quote: String,
}

pub fn normalize_namespace(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 80 {
        return Err("Rule namespace must be <= 80 characters (e.g. `design/disclosures`).".into());
    }
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return Err("Rule namespace must not start or end with `/` (e.g. `design/disclosures`).".into());
    }
    let segs: Vec<&str> = trimmed.split('/').collect();
    if segs.len() > 4 {
        return Err("Rule namespace depth must be at most 4 segments (e.g. `design/disclosures`).".into());
    }
    for seg in &segs {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            return Err("Rule namespace contains an empty or relative segment.".into());
        }
        if !seg.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')) {
            return Err(format!("Invalid rule namespace segment `{seg}`; use lowercase letters, digits, `-`, or `_`."));
        }
    }
    Ok(segs.join("/"))
}

pub fn rule_namespace(r: &Value) -> String {
    let direct = r["namespace"].as_str().unwrap_or("").trim();
    if !direct.is_empty() {
        return direct.to_ascii_lowercase();
    }
    super::rule_when_obj(r)
        .and_then(|o| o.get("namespace").and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase()))
        .unwrap_or_default()
}

pub fn namespace_matches(rule_ns: &str, filter: &str) -> bool {
    let f = filter.trim().trim_matches('/').to_ascii_lowercase();
    if f.is_empty() {
        return true;
    }
    let ns = rule_ns.trim().trim_matches('/').to_ascii_lowercase();
    ns == f || ns.starts_with(&format!("{f}/"))
}

pub fn is_valid_http_url(raw: &str) -> bool {
    let u = raw.trim();
    let rest = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"));
    let Some(after) = rest else { return false };
    if after.is_empty() || after.chars().any(char::is_whitespace) {
        return false;
    }
    let host = after.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && (host.contains('.') || host.eq_ignore_ascii_case("localhost") || host.starts_with("localhost:"))
}

pub fn normalize_provenance(
    source_kind: &str,
    source_url: &str,
    quote: &str,
    source_quote: &str,
    allow_system: bool,
) -> Result<NormalizedProvenance, String> {
    let eff_quote = {
        let sq = source_quote.trim();
        if !sq.is_empty() { sq } else { quote.trim() }
    };
    if eff_quote.is_empty() {
        return Err("give the rule and the owner's exact words (`quote` or `source_quote`)".into());
    }
    let url = source_url.trim();
    let raw_kind = source_kind.trim().to_ascii_lowercase();
    let eff_kind = if raw_kind.is_empty() {
        if !url.is_empty() { "external_reference" } else { "owner_prompt" }
    } else {
        raw_kind.as_str()
    };
    match eff_kind {
        "owner_prompt" => {
            if !url.is_empty() {
                return Err("Pass `source_kind: \"external_reference\"` when attributing a rule to `source_url`.".into());
            }
            Ok(NormalizedProvenance {
                source_kind: "owner_prompt".into(),
                source_url: String::new(),
                source_quote: eff_quote.into(),
            })
        }
        "external_reference" => {
            if !is_valid_http_url(url) {
                return Err("External reference rules require a valid `source_url` (http:// or https://) attributing the linked post, doc, or skill.".into());
            }
            Ok(NormalizedProvenance {
                source_kind: "external_reference".into(),
                source_url: url.into(),
                source_quote: eff_quote.into(),
            })
        }
        "system" if allow_system => Ok(NormalizedProvenance {
            source_kind: "system".into(),
            source_url: if is_valid_http_url(url) { url.into() } else { String::new() },
            source_quote: eff_quote.into(),
        }),
        other => Err(format!(
            "Invalid `source_kind` '{other}'; use `owner_prompt` (verbatim owner quote) or `external_reference` (with `source_url`)."
        )),
    }
}

pub fn normalize_for_match(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn quote_segments(quote: &str) -> Vec<String> {
    quote
        .replace('…', "...")
        .split("...")
        .map(normalize_for_match)
        .filter(|s| s.chars().count() >= 2)
        .collect()
}

pub fn quote_grounded_in_corpus(quote: &str, corpus: &[String]) -> bool {
    let segs = quote_segments(quote);
    if segs.is_empty() || corpus.is_empty() {
        return false;
    }
    let norm_corpus: Vec<String> = corpus.iter().map(|c| normalize_for_match(c)).filter(|s| !s.is_empty()).collect();
    if norm_corpus.is_empty() {
        return false;
    }
    segs.iter().all(|seg| norm_corpus.iter().any(|doc| doc.contains(seg.as_str())))
}

fn strip_url_query(raw: &str) -> String {
    let u = raw.trim().to_ascii_lowercase();
    let base = u.split(['?', '#']).next().unwrap_or(&u);
    base.trim_end_matches('/').to_string()
}

pub fn external_reference_grounded_in_corpus(source_url: &str, source_quote: &str, corpus: &[String]) -> bool {
    if !is_valid_http_url(source_url) || corpus.is_empty() {
        return false;
    }
    let clean_url = strip_url_query(source_url);
    if !clean_url.is_empty() && corpus.iter().any(|doc| doc.to_ascii_lowercase().contains(&clean_url)) {
        return true;
    }
    quote_grounded_in_corpus(source_quote, corpus)
}
