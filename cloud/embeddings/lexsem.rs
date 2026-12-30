//! Deterministic zero-dependency semantic-lexical fallback `Embedder`.

use super::math::{l2_normalize, Embedder};
use std::collections::HashSet;

pub const LEXSEM_DIMS: usize = 256;
pub const LEXSEM_MODEL_ID: &str = "hive-lexsem-v1";

#[derive(Debug, Default, Clone, Copy)]
pub struct LexicalSemanticEmbedder;

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "that", "with", "this", "from", "are", "was", "were", "have", "has",
    "had", "but", "not", "you", "your", "our", "their", "they", "them", "its", "into", "onto",
    "over", "under", "about", "after", "before", "when", "where", "what", "which", "who", "how",
    "why", "can", "could", "should", "would", "will", "just", "also", "then", "than", "very",
    "some", "more", "most", "much", "such", "only", "each", "both", "any", "all", "one", "two",
];

/// Domain-general semantic equivalence clusters that bridge zero-keyword-overlap paraphrases
/// in offline / fallback mode when a local neural ONNX runtime is not installed.
const CONCEPT_GROUPS: &[(&str, &[&str])] = &[
    ("ui_border", &["border", "outline", "stroke", "frame", "hairline", "divider", "separator", "contour", "edge", "ring", "bezel", "perimeter"]),
    ("multiplicity_dup", &["double", "duplicate", "nested", "repeat", "repeated", "redundant", "dual", "extra", "wrapper", "stacked", "layered", "overlap", "overlapping", "twice", "multiple"]),
    ("ui_container", &["card", "modal", "dialog", "panel", "sheet", "popover", "drawer", "container", "surface", "tile", "banner", "toast", "popup", "window", "widget", "box"]),
    ("ui_minimal", &["minimal", "clean", "clutter", "compact", "sparse", "dense", "busy", "chrome", "badge", "chip", "pill", "toggle", "button", "subtitle", "inline"]),
    ("ui_layout", &["sidebar", "header", "footer", "toolbar", "navbar", "tab", "scroll", "overflow", "align", "margin", "padding", "spacing", "layout", "grid", "column", "width", "height"]),
    ("perf_latency", &["slow", "latency", "stall", "lag", "timeout", "hang", "freeze", "sluggish", "bottleneck", "fast", "quick", "speed", "instant", "startup", "boot", "responsive"]),
    ("defect_crash", &["crash", "panic", "error", "fail", "failure", "broken", "exception", "bug", "defect", "regression", "corrupt", "glitch", "mismatch", "desync", "leak", "deadlock", "race", "flicker"]),
    ("security_secret", &["secret", "token", "credential", "password", "passwd", "passcode", "apikey", "auth", "login", "signin", "oauth", "cookie", "vault", "private", "sensitive", "key"]),
    ("policy_rule", &["rule", "policy", "guardrail", "constraint", "preference", "guideline", "invariant", "guard", "enforce", "compliance", "prohibit", "forbid", "ban", "never", "avoid", "stop"]),
    ("policy_allow", &["allow", "permit", "enable", "restore", "direct", "directly", "always", "prefer", "keep", "approve", "accept"]),
    ("storage_db", &["database", "sqlite", "schema", "migration", "alter", "index", "table", "column", "query", "wal", "vacuum", "persist", "storage", "snapshot", "fts", "vector", "embedding"]),
    ("deploy_ci", &["deploy", "release", "build", "compile", "cargo", "clippy", "workflow", "pipeline", "restart", "service", "binary", "publish", "push", "ship", "test", "verify", "ci"]),
    ("comms_people", &["email", "mail", "message", "send", "reply", "contact", "person", "advisor", "colleague", "professor", "friend", "family", "teammate", "recipient", "outreach", "newsletter"]),
    ("schedule_travel", &["meeting", "calendar", "schedule", "appointment", "flight", "travel", "hotel", "trip", "airport", "reminder", "deadline", "agenda", "event", "booking"]),
    ("location_home", &["address", "home", "apartment", "street", "city", "zip", "location", "residence", "office", "campus"]),
    ("agent_work", &["task", "history", "memory", "recall", "search", "find", "lookup", "summary", "outcome", "prompt", "request", "session", "agent", "subagent", "worker", "playbook", "steps", "workflow"]),
    ("approval_gate", &["approval", "confirm", "confirmation", "irreversible", "destructive", "delete", "remove", "drop", "purge", "discard", "oneway"]),
    ("code_ast", &["regex", "pattern", "glob", "ast", "parser", "syntax", "matcher", "literal", "diff", "patch", "refactor", "upstream", "generator", "template", "sibling"]),
    ("finance_tax", &["tax", "invoice", "receipt", "billing", "payment", "budget", "expense", "quarterly", "filing", "accounting", "refund", "subscription", "price", "cost"]),
    ("device_platform", &["mac", "macos", "iphone", "ios", "android", "phone", "mobile", "browser", "safari", "chrome", "desktop", "linux", "windows", "extension"]),
];

fn split_identifier_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && prev_lower && cur.len() >= 2 {
                out.push(cur.to_ascii_lowercase());
                cur.clear();
            }
            cur.push(ch);
            prev_lower = ch.is_ascii_lowercase();
        } else {
            if cur.len() >= 2 {
                out.push(cur.to_ascii_lowercase());
            }
            cur.clear();
            prev_lower = false;
        }
    }
    if cur.len() >= 2 {
        out.push(cur.to_ascii_lowercase());
    }
    out
}

/// Lightweight morphological stemmer for deterministic lexical-semantic projection.
pub fn stem_word(word: &str) -> String {
    let w = word.trim().to_ascii_lowercase();
    if w.len() <= 3 {
        return w;
    }
    for (sfx, rep) in [
        ("ations", "at"),
        ("ation", "at"),
        ("ments", ""),
        ("ment", ""),
        ("nesses", ""),
        ("ness", ""),
        ("ities", "it"),
        ("ity", "it"),
        ("ings", ""),
        ("ing", ""),
        ("edly", ""),
        ("ies", "y"),
        ("ied", "y"),
        ("ers", ""),
        ("est", ""),
        ("ful", ""),
        ("ous", ""),
        ("ive", ""),
        ("ize", ""),
        ("ise", ""),
        ("ed", ""),
        ("es", ""),
        ("ly", ""),
        ("s", ""),
    ] {
        if let Some(base) = w.strip_suffix(sfx) {
            if base.len() >= 3 {
                let mut res = format!("{base}{rep}");
                // Collapse doubled trailing consonant (e.g. "running" -> "runn" -> "run").
                let bytes = res.as_bytes();
                if bytes.len() >= 4 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] && !matches!(bytes[bytes.len() - 1], b'l' | b's' | b'z') {
                    res.pop();
                }
                return res;
            }
        }
    }
    w
}

#[inline]
fn hash64(seed: u64, data: &[u8]) -> u64 {
    let mut h = seed ^ 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51afd7ed558ccd);
    h ^= h >> 33;
    h
}

#[inline]
fn add_hashed_feature(vec: &mut [f32], salt: u64, feat: &str, weight: f32) {
    let h1 = hash64(salt, feat.as_bytes());
    let h2 = hash64(salt ^ 0x9e3779b97f4a7c15, feat.as_bytes());
    let dims = vec.len();
    let idx1 = (h1 as usize) % dims;
    let sign1 = if (h1 >> 63) == 0 { 1.0 } else { -1.0 };
    vec[idx1] += sign1 * weight;
    let idx2 = (h2 as usize) % dims;
    let sign2 = if (h2 >> 63) == 0 { 1.0 } else { -1.0 };
    vec[idx2] += sign2 * (weight * std::f32::consts::FRAC_1_SQRT_2);
}

impl Embedder for LexicalSemanticEmbedder {
    fn model_id(&self) -> &str {
        LEXSEM_MODEL_ID
    }

    fn dims(&self) -> usize {
        LEXSEM_DIMS
    }

    fn backend_name(&self) -> &str {
        "lexical-semantic"
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        let mut v = vec![0.0f32; LEXSEM_DIMS];
        let raw_tokens = split_identifier_tokens(text);
        if raw_tokens.is_empty() {
            return v;
        }
        let mut stems: Vec<String> = Vec::with_capacity(raw_tokens.len());
        let mut seen_concepts: HashSet<&'static str> = HashSet::new();
        for tok in raw_tokens.iter().take(192) {
            if STOPWORDS.contains(&tok.as_str()) {
                continue;
            }
            let st = stem_word(tok);
            if st.len() < 2 {
                continue;
            }
            // 1. Word stem channel.
            add_hashed_feature(&mut v, 0x11a5_22b6, &st, 1.0);
            // 2. Subword character 3-gram & 4-gram channel.
            let padded = format!("<{st}>");
            let b = padded.as_bytes();
            if b.len() >= 3 {
                for w in b.windows(3) {
                    if let Ok(g) = std::str::from_utf8(w) {
                        add_hashed_feature(&mut v, 0x33c7_44d8, g, 0.25);
                    }
                }
            }
            if b.len() >= 4 {
                for w in b.windows(4) {
                    if let Ok(g) = std::str::from_utf8(w) {
                        add_hashed_feature(&mut v, 0x55e9_66fa, g, 0.20);
                    }
                }
            }
            // 3. Semantic concept-cluster channel (paraphrase bridge).
            for (cid, members) in CONCEPT_GROUPS {
                if members.iter().any(|&m| m == tok.as_str() || m == st.as_str() || stem_word(m) == st)
                    && seen_concepts.insert(*cid)
                {
                    add_hashed_feature(&mut v, 0x770b_881c, cid, 2.2);
                }
            }
            stems.push(st);
        }
        // 4. Stem bigrams for local phrase cohesion.
        for pair in stems.windows(2).take(96) {
            let bg = format!("{}_{}", pair[0], pair[1]);
            add_hashed_feature(&mut v, 0x992d_aa3e, &bg, 0.55);
        }
        l2_normalize(&mut v);
        v
    }
}
