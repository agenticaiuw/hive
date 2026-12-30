//! Selective hybrid vector embedding primitives: pure-Rust Int8 quantization, SIMD-friendly
//! cosine similarity, Reciprocal Rank Fusion (RRF), distilled text normalization, and a
//! zero-dependency deterministic semantic-lexical fallback `Embedder`.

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

mod fusion;
mod lexsem;
mod math;

pub use fusion::{content_hash_hex, rrf_fuse, strip_details_and_distill};
pub use lexsem::{stem_word, LexicalSemanticEmbedder, LEXSEM_DIMS, LEXSEM_MODEL_ID};
pub use math::{
    cosine_f32, cosine_i8_unit, dequantize_i8, l2_normalize, quantize_i8, Embedder, QuantizedVec,
};

#[cfg(test)]
mod tests;
