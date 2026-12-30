//! Taste Manifesto compiler, semantic prose deduplicator, declarative rule-to-verifier auto-compiler,
//! native worker JIT matching, and pre-flight alignment guidance.

use serde_json::{json, Value};

pub const DEFAULT_MANIFESTO_CHARS: usize = 1600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledCheckKind {
    CmdGuard { deny_patterns: Vec<String> },
    DependencyBan { packages: Vec<String> },
    DiffBan { literals: Vec<String>, path_glob: String },
    RouteUnique { path_glob: String },
    DomAssert { forbidden_tags: Vec<String>, forbidden_css: Vec<String>, required_attr: Option<String>, path_glob: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledCheck {
    pub rule_id: i64,
    pub check_type: &'static str,
    pub kind: CompiledCheckKind,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct TasteManifesto {
    pub text: String,
    pub rule_ids: Vec<i64>,
    pub deduped_count: usize,
    pub omitted_count: usize,
    pub compiled_checks: Vec<CompiledCheck>,
}

mod checks;
mod eval;
mod manifesto;
mod prose;

pub use checks::{
    compile_rule_checks, compile_single_rule_check, is_compiled_rule, is_runtime_enforced_verifier,
};
pub use eval::{
    evaluate_diff_checks, evaluate_pretool_checks, match_native_jit_rules,
    preflight_alignment_guidance,
};
pub use manifesto::compile_taste_manifesto;
pub use prose::{compact_rule_text, deduplicate_prose_indices, prose_tokens_overlap};

pub fn compile_verifier_metadata(text: &str) -> Option<(&'static str, Value)> {
    let low = text.to_ascii_lowercase();
    if low.contains("ask_owner") && low.contains("plain prose") && low.contains("decision") {
        return Some(("schema_eval", json!({"fn": "check_buried_decision_prose"})));
    }
    if (low.contains("raw internal") || low.contains("unexplained raw")) && (low.contains("task") || low.contains("rule") || low.contains("memory")) && low.contains("owner-facing") {
        return Some(("schema_eval", json!({"fn": "check_unexplained_internal_ids"})));
    }
    if (low.contains("hollow or empty outcome") || low.contains("nothing concrete to view") || low.contains("tangible, inspectable deliverables")) && low.contains("outcome") {
        return Some(("schema_eval", json!({"fn": "check_tangible_outcome_structure"})));
    }
    if prose::has_ascii_word(&low, "utc") && (["local timezone", "local time zone", "device timezone", "device time zone", "instead of utc", "rather than raw utc", "rather than utc", "not in utc"].iter().any(|p| low.contains(p)) || (prose::is_prohib(&low) && ["timestamp", "timeline", "eta", "time"].iter().any(|t| low.contains(t)))) {
        return Some(("schema_eval", json!({"fn": "check_raw_utc_timestamps"})));
    }
    let pkgs = prose::dep_ban_pkgs(text, &low);
    if !pkgs.is_empty() { return Some(("dependency_ban", json!({"packages": pkgs}))); }
    if (low.contains("unique") || low.contains("no duplicate") || low.contains("never duplicate")) && (low.contains("route") || low.contains("endpoint")) { return Some(("route_unique", json!({}))); }
    if prose::is_prohib(&low) {
        let bts = prose::backtick_tokens(text);
        if !bts.is_empty() && ["never run ", "do not run ", "don't run ", "never execute ", "ban command "].iter().any(|p| low.find(p).is_some_and(|i| low[i + p.len()..].chars().take(24).any(|c| c == '`'))) { return Some(("cmd_guard", json!({"deny_patterns": bts}))); }
        if !bts.is_empty() && ["never use ", "do not use ", "don't use ", "never introduce ", "do not introduce ", "ban "].iter().any(|p| low.contains(p)) {
            let lits: Vec<String> = bts.into_iter().filter(|t| t.len() >= 3 && (t.contains(['(', '<', ':', '_', '-']) || t.chars().any(|c| c.is_ascii_uppercase()))).collect();
            if !lits.is_empty() { return Some(("diff_ban", json!({"literals": lits}))); }
        }
    }
    None
}

pub const IMPLEMENTED_VERIFIER_KINDS: &[&str] = &[
    "cmd_guard", "dependency_ban", "diff_ban",
    "route_unique", "dom_assert", "css_dark_mode", "no_native_dropdown",
    "schema_eval",
];

pub const IMPLEMENTED_SCHEMA_EVAL_FNS: &[&str] = &[
    "check_buried_decision_prose",
    "check_unexplained_internal_ids",
    "check_tangible_outcome_structure",
    "check_raw_utc_timestamps",
];

#[cfg(test)]
mod tests;
