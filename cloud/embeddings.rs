//! Selective hybrid vector embedding primitives: pure-Rust Int8 quantization, SIMD-friendly
//! cosine similarity, Reciprocal Rank Fusion (RRF), distilled text normalization, and a
//! zero-dependency deterministic semantic-lexical fallback `Embedder`.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

pub const ENTITY_OWNER_PROMPT: &str = "owner_prompt";
pub const ENTITY_BUG_CLASS: &str = "bug_class";
pub const ENTITY_MEMORY: &str = "memory";
pub const ENTITY_RULE: &str = "rule";
pub const ENTITY_TASK_SUMMARY: &str = "task_summary";

pub const ALL_ENTITY_KINDS: &[&str] = &[
    ENTITY_OWNER_PROMPT,
    ENTITY_BUG_CLASS,
    ENTITY_MEMORY,
    ENTITY_RULE,
    ENTITY_TASK_SUMMARY,
];

pub const LEXSEM_DIMS: usize = 256;
pub const LEXSEM_MODEL_ID: &str = "hive-lexsem-v1";

/// Compact Int8-quantized unit vector (~3.9× smaller than f32 with >=0.999 cosine fidelity).
#[derive(Debug, Clone, PartialEq)]
pub struct QuantizedVec {
    pub dims: u16,
    pub scale: f32,
    pub bytes: Vec<u8>,
}

/// Embedding backend contract (implemented by local neural ONNX and deterministic fallback).
pub trait Embedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn dims(&self) -> usize;
    fn backend_name(&self) -> &str;
    fn embed(&self, text: &str) -> Vec<f32>;

    fn embed_quantized(&self, text: &str) -> QuantizedVec {
        let mut v = self.embed(text);
        l2_normalize(&mut v);
        quantize_i8(&v)
    }
}

/// L2-normalizes a slice in place (leaving zero vectors untouched).
pub fn l2_normalize(v: &mut [f32]) {
    let norm_sq: f32 = v.iter().map(|&x| x * x).sum();
    if norm_sq > 1e-12 {
        let inv = 1.0 / norm_sq.sqrt();
        for x in v.iter_mut() {
            *x *= inv;
        }
    }
}

/// Exact cosine similarity between two f32 vectors.
pub fn cosine_f32(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-12 {
        (dot / denom).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Symmetric per-vector Int8 quantization (`[-127, 127]`) of an L2-normalized vector.
pub fn quantize_i8(unit_vec: &[f32]) -> QuantizedVec {
    let max_abs = unit_vec.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    let scale = if max_abs > 1e-12 { max_abs / 127.0 } else { 1.0 };
    let inv = if max_abs > 1e-12 { 127.0 / max_abs } else { 0.0 };
    let mut bytes = Vec::with_capacity(unit_vec.len());
    for &x in unit_vec {
        let q = (x * inv).round().clamp(-127.0, 127.0) as i8;
        bytes.push(q as u8);
    }
    QuantizedVec {
        dims: unit_vec.len().min(u16::MAX as usize) as u16,
        scale,
        bytes,
    }
}

/// Reconstructs an f32 approximation from an Int8-quantized vector.
pub fn dequantize_i8(bytes: &[u8], scale: f32) -> Vec<f32> {
    bytes.iter().map(|&b| (b as i8) as f32 * scale).collect()
}

/// Fast pure-Rust Int8 dot-product cosine similarity for two quantized unit vectors.
/// Unrolled 8-way so LLVM auto-vectorizes cleanly to NEON/SSE/AVX2 with zero unsafe code.
#[inline]
pub fn cosine_i8_unit(a_bytes: &[u8], a_scale: f32, b_bytes: &[u8], b_scale: f32) -> f32 {
    let len = a_bytes.len();
    if len == 0 || len != b_bytes.len() {
        return 0.0;
    }
    let mut s0 = 0i32;
    let mut s1 = 0i32;
    let mut s2 = 0i32;
    let mut s3 = 0i32;
    let mut s4 = 0i32;
    let mut s5 = 0i32;
    let mut s6 = 0i32;
    let mut s7 = 0i32;

    let (chunks_a, rem_a) = a_bytes.as_chunks::<8>();
    let (chunks_b, rem_b) = b_bytes.as_chunks::<8>();
    for (ca, cb) in chunks_a.iter().zip(chunks_b.iter()) {
        s0 += (ca[0] as i8) as i32 * (cb[0] as i8) as i32;
        s1 += (ca[1] as i8) as i32 * (cb[1] as i8) as i32;
        s2 += (ca[2] as i8) as i32 * (cb[2] as i8) as i32;
        s3 += (ca[3] as i8) as i32 * (cb[3] as i8) as i32;
        s4 += (ca[4] as i8) as i32 * (cb[4] as i8) as i32;
        s5 += (ca[5] as i8) as i32 * (cb[5] as i8) as i32;
        s6 += (ca[6] as i8) as i32 * (cb[6] as i8) as i32;
        s7 += (ca[7] as i8) as i32 * (cb[7] as i8) as i32;
    }
    let mut dot = s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7;
    for (&x, &y) in rem_a.iter().zip(rem_b.iter()) {
        dot += (x as i8) as i32 * (y as i8) as i32;
    }
    ((dot as f32) * a_scale * b_scale).clamp(-1.0, 1.0)
}

/// Deterministic 128-bit FNV-1a hex content hash (whitespace-normalized) for incremental dedup.
pub fn content_hash_hex(text: &str) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0xaf63dc4c8601ec8c;
    let mut prev_ws = true;
    for b in text.bytes() {
        let is_ws = b.is_ascii_whitespace();
        if is_ws {
            if prev_ws {
                continue;
            }
            prev_ws = true;
            h1 ^= b' ' as u64;
            h1 = h1.wrapping_mul(0x100000001b3);
            h2 ^= (b' ' as u64).wrapping_add(0x9e);
            h2 = h2.wrapping_mul(0x100000001b3);
        } else {
            prev_ws = false;
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x100000001b3);
            h2 ^= (b.rotate_left(3)) as u64;
            h2 = h2.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h1:016x}{h2:016x}")
}

/// Reciprocal Rank Fusion across weighted ranked candidate lists (`k` typically `60.0`).
pub fn rrf_fuse<K: Eq + Hash + Clone>(rankings: &[(&[K], f64)], k: f64) -> Vec<(K, f64)> {
    let k = k.max(1.0);
    let mut scores: HashMap<K, f64> = HashMap::new();
    let mut first_pos: HashMap<K, usize> = HashMap::new();
    let mut seq = 0usize;
    for (list, weight) in rankings {
        if *weight <= 0.0 {
            continue;
        }
        for (rank, key) in list.iter().enumerate() {
            let delta = *weight / (k + (rank as f64) + 1.0);
            *scores.entry(key.clone()).or_insert(0.0) += delta;
            first_pos.entry(key.clone()).or_insert_with(|| {
                let p = seq;
                seq += 1;
                p
            });
        }
    }
    let mut out: Vec<(K, f64)> = scores.into_iter().collect();
    out.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| first_pos.get(&a.0).cmp(&first_pos.get(&b.0)))
    });
    out
}

/// Strips `<details>...</details>` blocks, fenced code blocks, and noisy markdown formatting
/// so distilled task outcomes and notes never embed raw logs or command stdout.
pub fn strip_details_and_distill(raw: &str, max_chars: usize) -> String {
    let mut no_details = String::with_capacity(raw.len().min(max_chars.saturating_mul(2).max(256)));
    let lower = raw.to_ascii_lowercase();
    let mut i = 0usize;
    while i < raw.len() {
        if let Some(rel) = lower[i..].find("<details") {
            no_details.push_str(&raw[i..i + rel]);
            let after_open = i + rel;
            if let Some(close_rel) = lower[after_open..].find("</details>") {
                i = after_open + close_rel + "</details>".len();
            } else {
                break;
            }
        } else {
            no_details.push_str(&raw[i..]);
            break;
        }
    }
    let mut cleaned = String::new();
    let mut in_fence = false;
    for line in no_details.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || t.is_empty() || t.starts_with("![") {
            continue;
        }
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        cleaned.push_str(t);
        if cleaned.chars().count() >= max_chars.saturating_add(64) {
            break;
        }
    }
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::short(&collapsed, max_chars)
}

// ---------------------------------------------------------------------------
// Deterministic zero-dependency semantic-lexical fallback Embedder
// ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int8_quantization_preserves_cosine_fidelity_above_0_999() {
        let emb = LexicalSemanticEmbedder;
        let samples = [
            "double borders on cards in modal dialog",
            "nested outline strokes on dialog panels",
            "sqlite migration alter table index startup crash",
            "quarterly tax filing deadline for accounting",
            "save owner preference as scoped hive rule",
            "never echo raw api token credentials in error logs",
        ];
        let f32s: Vec<Vec<f32>> = samples.iter().map(|s| emb.embed(s)).collect();
        let q8s: Vec<QuantizedVec> = f32s.iter().map(|v| quantize_i8(v)).collect();
        for (v, q) in f32s.iter().zip(q8s.iter()) {
            let recon = dequantize_i8(&q.bytes, q.scale);
            let fid = cosine_f32(v, &recon);
            assert!(fid >= 0.999, "self cosine fidelity {fid} < 0.999");
        }
        for i in 0..samples.len() {
            for j in i..samples.len() {
                let exact = cosine_f32(&f32s[i], &f32s[j]);
                let approx = cosine_i8_unit(&q8s[i].bytes, q8s[i].scale, &q8s[j].bytes, q8s[j].scale);
                assert!(
                    (exact - approx).abs() < 0.015,
                    "pair ({i},{j}) exact={exact:.4} approx={approx:.4}"
                );
            }
        }
    }

    #[test]
    fn zero_keyword_overlap_paraphrase_scores_far_above_unrelated() {
        let emb = LexicalSemanticEmbedder;
        let a = emb.embed_quantized("double borders on cards");
        let b = emb.embed_quantized("nested outline strokes on modal");
        let u = emb.embed_quantized("quarterly tax filing deadline");
        let sim_ab = cosine_i8_unit(&a.bytes, a.scale, &b.bytes, b.scale);
        let sim_au = cosine_i8_unit(&a.bytes, a.scale, &u.bytes, u.scale);
        assert!(sim_ab > 0.45, "expected high paraphrase similarity, got {sim_ab:.4}");
        assert!(sim_ab > sim_au + 0.35, "expected clear margin: ab={sim_ab:.4} au={sim_au:.4}");
    }

    #[test]
    fn rrf_combines_lexical_and_vector_rankings_cleanly() {
        let lex = vec!["doc_a", "doc_b", "doc_c"];
        let sem = vec!["doc_b", "doc_d", "doc_a"];
        let fused = rrf_fuse(&[(&lex, 1.0), (&sem, 1.0)], 60.0);
        assert_eq!(fused[0].0, "doc_b");
        assert_eq!(fused[1].0, "doc_a");
        assert!(fused.iter().any(|(k, _)| *k == "doc_d"));
    }

    #[test]
    fn strip_details_removes_raw_log_blocks_and_fences() {
        let raw = "Fixed migration order.\n<details><summary>Details</summary>\n```\nraw huge stdout log\n```\n</details>\nVerified green.";
        let clean = strip_details_and_distill(raw, 200);
        assert!(clean.contains("Fixed migration order."));
        assert!(clean.contains("Verified green."));
        assert!(!clean.contains("raw huge stdout"));
    }
}
