//! Content hashing, Reciprocal Rank Fusion (RRF), and distilled text normalization.

use std::collections::HashMap;
use std::hash::Hash;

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
