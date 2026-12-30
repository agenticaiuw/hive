//! Deterministic rule matching, shell/path guards, anti-bloat & bug-fix test gates, and intent audit.

#[allow(unused_imports)]
use serde_json::{json, Value};
#[allow(unused_imports)]
use std::collections::{HashMap, HashSet};
#[allow(unused_imports)]
use std::path::Path;
#[allow(unused_imports)]
use std::process::Command;

mod bloat;
mod effect;
mod format;
mod glob;
mod guards;
mod match_rules;
mod outbound;
mod wrangler;
pub mod compiler;
pub mod copy_verifiers;
pub mod dry_run;
pub mod mac_gui;
pub mod outcome_verifiers;
pub mod provenance;
pub mod rationale;
pub mod secret_guard;
pub mod verifiers;

pub use bloat::*;
pub use compiler::*;
pub use dry_run::*;
pub use effect::{classify_tool_effect, is_reversible_trash_cmd, EffectClass};
pub use format::{augment_bug_class_schemas, format_rule_with_why, format_rules_organized};
pub use glob::{content_words, glob_matches, is_edit_tool, is_ui_file, word_stem_eq};
pub use guards::*;
pub use mac_gui::*;
pub use match_rules::{
    category_matches, infer_enforcement_mode, is_jit_rule, is_negative_guardrail, match_jit_rules,
    rule_category, select_context_rules, when_matches, workspace_pins,
};
pub use outbound::*;
pub use provenance::*;
pub use secret_guard::{check_diff_for_secrets, check_text_for_secrets};

use glob::rule_glob_matches;
pub(super) use match_rules::{consequence_weight_low, is_jit_when, rule_when_obj, when_obj_matches};

#[path = "../audit.rs"]
mod audit;
pub use audit::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod jit_regression_tests {
    use super::*;
    #[test]
    fn browser_tool_glob_and_video_category_fire_in_jit_matching() {
        let rows = vec![
            json!({"id": 310, "scope": "", "text": "Use real Safari/Chrome session first", "when_json": r#"{"tool_glob":"*browser*"}"#}),
            json!({"id": 311, "scope": "", "text": "Keep video edits aligned to audio sync markers and verify keyframe cuts"}),
            json!({"id": 312, "scope": "", "text": "Inspect rendered frames before shipping video exports", "when_json": r#"{"category":"video"}"#}),
        ];
        let ids = |p: &str, t: &str, c: &str| match_jit_rules(&rows, p, t, c, "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>();
        for bt in ["browser_open", "browser_click", "browser_js", "browser_screenshot"] { assert_eq!(ids("", bt, ""), vec![310]); }
        assert!(ids("src/app.rs", "edit_file", "").is_empty() && ids("CoreServices.framework/foo", "read_file", "").is_empty() && ids("src/iframe.html", "edit_file", "").is_empty());
        for (p, t, c) in [("out/demo.mp4", "write_file", ""), ("", "run_command", "ffmpeg -i in.mov out.mp4"), ("src/video_player.rs", "edit_file", ""), ("scripts/codec.py", "edit_file", ""), ("tools/extract_frame.py", "edit_file", ""), ("", "video_render", "")] {
            let got = ids(p, t, c); assert!(got.contains(&311) && got.contains(&312), "missed ({p},{t},{c}): {got:?}");
        }
    }
}
