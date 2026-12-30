use super::*;

#[test]
fn raises_pin_cap_and_protects_guardrails_and_when_rules_from_exposure_starvation() {
    let mut pin_rules: Vec<Value> = vec![json!({"id": 10, "scope": "", "text": "Follow the Bitter Lesson: prefer scalable general solutions.", "when_json": r#"{"pin_workspace":true}"#})];
    pin_rules.extend((1..=9i64).map(|i| json!({"id": 20 + i, "scope": "", "text": format!("Distinct pinned principle #{i} covering alpha_{i} beta_{i}."), "when_json": r#"{"pin_workspace":true}"#})));
    pin_rules.push(json!({"id": 90, "scope": "", "text": "Standing baseline workflow guidance for general tasks."}));
    let m = compile_taste_manifesto(&pin_rules, "session_start", "/repo/app", "", DEFAULT_MANIFESTO_CHARS);
    assert!(m.rule_ids.contains(&10) && m.rule_ids.iter().filter(|id| **id != 90).count() >= 10, "pins={:?}", m.rule_ids);
    let starve_rules = vec![
        json!({"id": 1, "scope": "", "exposures": 40, "acks": 0, "text": "Prefer concise commit descriptions for chores."}),
        json!({"id": 2, "scope": "", "exposures": 40, "acks": 0, "enforcement_mode": "negative_guardrail", "text": "Verify rollback plans before altering storage layout."}),
        json!({"id": 3, "scope": "", "exposures": 40, "acks": 0, "text": "Keep workspace formatting consistent with local linter.", "when_json": r#"{"workspace_only":true}"#}),
        json!({"id": 4, "scope": "", "exposures": 40, "acks": 0, "text": "Never bypass authentication checks on internal routes."}),
    ];
    let ms = compile_taste_manifesto(&starve_rules, "session_start", "/repo/app", "", DEFAULT_MANIFESTO_CHARS);
    assert!(ms.rule_ids.contains(&1) && ms.rule_ids.contains(&2) && ms.rule_ids.contains(&3) && ms.rule_ids.contains(&4), "standing rules must never be starved out: ids={:?}", ms.rule_ids);
    let dir = std::env::temp_dir().join(format!("hive-mid-dot-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let stage = dir.join("stage.js");
    let _ = std::fs::write(&stage, "const label = '$0 Free · Open Source · Self-Hosted';\n");
    let (vk, vc) = super::super::verifiers::compile_verifier_for_rule("Never concatenate labels with middle-dot separators").unwrap();
    let checks = compile_rule_checks(&[json!({"id": 316, "text": "No middle dots", "verifier_kind": vk, "verifier_config": vc.to_string()})]);
    let viols = evaluate_diff_checks(&checks, &dir, "HEAD", &[stage.to_string_lossy().into_owned()]);
    assert!(!viols.is_empty(), "non-git visual render script with middle dot must be caught");
    assert!(evaluate_pretool_checks(&checks, "ui/foo.test.mjs", "edit_file", "", "const x = 'A · B';").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
