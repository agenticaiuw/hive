use super::*;

#[test]
fn visible_surface_rejects_empty_comment_only_and_details_only_outcomes() {
    for bad in [
        "",
        "   \n\t  ",
        "<!-- internal note only -->",
        "<details><summary>Details</summary>Shipped abc123.</details>",
        "  <DETAILS><summary>Log</summary>All 8 CI checks passed.</DETAILS>",
        "<!-- comment -->\n<details><summary>Details</summary>Hidden answer.</details>",
    ] {
        assert!(
            check_visible_outcome_surface(bad, "", "", "").is_some(),
            "expected rejection for {bad:?}"
        );
    }
    assert!(check_visible_outcome_surface("", "<div>Preview</div>", "", "").is_some(), "legacy outcome_html must not satisfy empty outcome surface");
    assert!(check_visible_outcome_surface("<details><summary>Log</summary>ok</details>", "", "--- a\n+++ b\n", "").is_none());
    assert!(check_visible_outcome_surface("![Shot](/api/files/1)", "", "", "").is_none());
    assert!(check_visible_outcome_surface("```sh\nPASS: 12/12\n```", "", "", "").is_none());
    assert!(check_visible_outcome_surface("Yes — 42ms p99 across 3 runs.", "", "", "").is_none());
    assert!(check_visible_outcome_surface("中文摘要 — 已完成。\n<details><summary>Log</summary>ok</details>", "", "", "").is_none());
}

#[test]
fn tangible_structure_rejects_hollow_filename_ci_summaries_and_bare_done_on_substantive_tasks() {
    let hollow_meta = "Compiled active engineering and UI/design rules into executable DOM (`ui-verify.mjs`), pixel/layout (`mockup-verify.mjs`), AST/structural (`.hive/check-structure.mjs`), and schema/eval verifiers wired into `scripts/verify-ci.sh`, retired script-compiled rules from prose prompt budgets, and guarded against miscompiling non-command prohibitions.\n\nShipped to `origin/main` and live on `hive-server` with all 8 local CI checks passing.\n\n<details>\n<summary>Details</summary>\n- Commits: `731abb91`\n</details>";
    let err = check_tangible_outcome_structure(
        "Compile and enforce far more of Hive's active rules deterministically as executable verifiers/guards",
        "make more of them deterministic",
        hollow_meta,
        "",
        "",
        "",
    )
    .unwrap();
    assert!(err.contains("abstract engineering meta-summary"), "got: {err}");

    // Without <details> and without backticks, still caught deterministically.
    assert!(check_tangible_outcome_structure(
        "Compile and enforce active rules as deterministic verifiers",
        "make more of them deterministic",
        "Compiled rules into ui-verify.mjs, mockup-verify.mjs, and .hive/check-structure.mjs wired into scripts/verify-ci.sh with all 8 checks passing.",
        "",
        "",
        "",
    )
    .is_some());

    // Bare "Done" on a substantive multi-word task is rejected, while trivial 1-step task is allowed.
    assert!(check_tangible_outcome_structure(
        "Verify and finish Product Demo Video v2 S04-S06 deliverables",
        "Verify and finish Product Demo Video v2 S04-S06 deliverables",
        "Done",
        "",
        "",
        "",
    )
    .is_some());
    assert!(check_tangible_outcome_structure(
        "Rename sidebar label to Sessions",
        "rename sidebar label to Sessions",
        "Done",
        "",
        "",
        "",
    )
    .is_none());
}

#[test]
fn tangible_structure_accepts_concrete_before_after_tables_lists_visuals_and_diffs() {
    let title = "Compile and enforce far more of Hive's active rules deterministically";
    let quote = "make more of them deterministic";
    let with_table = "Compiled 5 active rules into deterministic verifiers:\n\n| Rule | Before | After |\n|---|---|---|\n| No yellow accents | Prompt prose | `ui-verify.mjs` blocks `#eab308` |\n| No phrase lists | Prompt prose | `.hive/check-structure.mjs` fails CI |";
    assert!(check_tangible_outcome_structure(title, quote, with_table, "", "", "").is_none());
    assert!(!outcome_needs_semantic_deliverable_check(title, quote, with_table, "", "", ""));

    let with_arrow = "Before: rules lived only in prompt prose (`ui-verify.mjs` did not check them) -> After: every PR now blocks yellow hexes and hardcoded phrase arrays automatically.";
    assert!(check_tangible_outcome_structure(title, quote, with_arrow, "", "", "").is_none());
    assert!(!outcome_needs_semantic_deliverable_check(title, quote, with_arrow, "", "", ""));

    let with_bullets = "Converted rules into executable checks:\n- Dark mode luminance check now rejects `#ffffff` in `ui-verify.mjs`\n- AST check now blocks `const WORDS: &[&str]` arrays in `.hive/check-structure.mjs`";
    assert!(check_tangible_outcome_structure(title, quote, with_bullets, "", "", "").is_none());

    let with_visual = "Compiled verifiers and captured the live check report.\n\n![Verifier output](/api/files/42)";
    assert!(check_tangible_outcome_structure(title, quote, with_visual, "", "", "").is_none());

    let with_diff = "Compiled verifiers across `ui-verify.mjs`, `mockup-verify.mjs`, and `scripts/verify-ci.sh`.";
    assert!(check_tangible_outcome_structure(title, quote, with_diff, "", "--- a/x\n+++ b/x\n", "").is_none());

    // Ambiguous flat prose without filenames routes to the lightweight semantic check.
    let ambiguous = "Implemented the new deterministic verifier architecture and shipped everything to production with all checks passing.";
    assert!(check_tangible_outcome_structure(title, quote, ambiguous, "", "", "").is_none());
    assert!(outcome_needs_semantic_deliverable_check(title, quote, ambiguous, "", "", ""));
}

#[test]
fn before_after_visual_gate_skips_backend_exclusions_data_comparisons_and_input_screenshots() {
    use crate::verifiers::{
        check_task_outcome_alignment_with_policy, check_task_outcome_alignment_with_policy_and_paths,
    };

    // Exact reported false-positive class: pure Python string/IPA fix with negated frontend clause,
    // "before/after IPA table", and "4 screenshot utterances" input noun modifier.
    let py_title = "Pure Python string/IPA code fix + single-threaded unittest ONLY";
    let py_quote = "Pure Python string/IPA code fix + single-threaded unittest ONLY! Do NOT touch any frontend files. Fix the 4 screenshot utterances and include a before/after IPA table.";
    let py_outcome = "Fixed IPA string mapping in `mapper.py` and verified all 4 utterances via unittest.\n\n| Utterance | Before | After |\n|---|---|---|\n| sample_1 | /a/ | /b/ |\n| sample_2 | /c/ | /d/ |";
    assert!(!requests_before_after_visual(py_title, py_quote));
    assert!(!requests_visual_deliverable(py_title, py_quote));
    assert!(!is_ui_visual_task(py_title, py_quote, ""));
    assert!(!is_ui_visual_task_with_touched(py_title, py_quote, "", &["backend/mapper.py".into(), "tests/test_mapper.py".into()]));
    assert!(check_task_outcome_alignment_with_policy(py_title, py_quote, py_outcome, "", "", true).is_none());
    assert!(check_task_outcome_alignment_with_policy(py_title, py_quote, py_outcome, "", "", false).is_none());
    assert!(check_task_outcome_alignment_with_policy_and_paths(py_title, py_quote, py_outcome, "", "", &["backend/mapper.py".into()], true).is_none());

    // Even without "Pure Python" or "Do NOT touch any frontend", data before/after + input-noun screenshot must NOT fire.
    let data_only_cases = [
        (
            "Fix pronunciation mapper for 4 screenshot utterances",
            "Update the mapper for the 4 screenshot utterances and output a before/after IPA table.",
        ),
        (
            "Show the 4 screenshot utterances in a before/after IPA table",
            "Fix the 4 screenshot utterances and show the 4 screenshot utterances in a before/after IPA table.",
        ),
        (
            "Optimize query latency",
            "Reduce p99 query time and include before/after latency metrics and before/after SQL query plan.",
        ),
        (
            "Fix JSON serializer mismatch from the screenshot",
            "Parse the payload from the screenshot and return before/after JSON output.",
        ),
        (
            "Fix bug shown in the screenshot",
            "The screenshot shows a 500 response; fix handler and report before/after logs.",
        ),
        (
            "Fix typos in the screenshot",
            "Attached screenshot lists 3 typos in config text; include an IPA table (before/after).",
        ),
        (
            "Benchmark parser throughput",
            "Show latency metrics before and after and print before/after output.",
        ),
        (
            "Fix HTTP header parser",
            "Handle duplicate HTTP header keys and print before/after output.",
        ),
        (
            "Fix IPA alignment and struct memory layout",
            "Repair forced alignment and uint64 parsing with before/after numbers.",
        ),
        (
            "Fix Before/After visual-proof gate false positive on pure backend tasks mentioning before/after text tables or screenshot utterances",
            "Fix visual-proof gate false positive on backend tasks mentioning before/after text tables or screenshot utterances.",
        ),
        (
            "Fix Before/After visual proof gate false positive on backend tasks",
            "Update visual proof gate to skip backend tasks mentioning before/after tables.",
        ),
    ];
    for (t, q) in data_only_cases {
        assert!(!requests_before_after_visual(t, q), "false positive requests_before_after_visual on ({t:?}, {q:?})");
        assert!(!requests_visual_deliverable(t, q), "false positive requests_visual_deliverable on ({t:?}, {q:?})");
        assert!(!is_ui_visual_task(t, q, ""), "false positive is_ui_visual_task on ({t:?}, {q:?})");
    }

    // Explicit UI-exclusion clauses must exempt tasks even when mentioning UI/frontend/CSS words in the prohibition.
    let exclusion_cases = [
        ("Fix string normalizer", "Do not touch any frontend files; fix header normalization."),
        ("Fix scorer", "Backend only: adjust card scoring and include before/after metrics."),
        ("Fix tokenizer", "No UI changes — non-UI refactor with before/after output."),
        ("Fix mapper", "Leave frontend files untouched; fix bug shown in the screenshot."),
        ("Fix parser", "Don’t edit `apps/ui/src/Card.svelte` or `.css` files; pure Python fix in `backend/parser.py`."),
        ("Fix handler", "This is not a UI task; skip screenshots and return before/after logs."),
    ];
    for (t, q) in exclusion_cases {
        assert!(!requests_before_after_visual(t, q), "exclusion failed requests_before_after_visual on ({t:?}, {q:?})");
        assert!(!requests_visual_deliverable(t, q), "exclusion failed requests_visual_deliverable on ({t:?}, {q:?})");
        assert!(!is_ui_visual_task(t, q, ""), "exclusion failed is_ui_visual_task on ({t:?}, {q:?})");
        let out = format!("Completed {t} in backend logic and verified unit tests pass:\n- Before -> After: `err` -> `ok`");
        assert_eq!(
            check_task_outcome_alignment_with_policy(t, q, &out, "", "", true),
            None,
            "alignment rejected excluded task ({t:?}, {q:?})"
        );
    }
}

#[test]
fn before_after_visual_gate_stays_strict_for_genuine_ui_and_visual_proof_tasks() {
    use crate::verifiers::{
        check_task_outcome_alignment_with_policy, check_task_outcome_alignment_with_policy_and_paths,
    };

    let prose_only = "Before -> After: tightened button padding and card spacing across desktop and mobile.";
    let single_shot = "Updated modal spacing.\n\n![After](/api/files/2)";
    let valid_pair = "Updated modal spacing.\n\n![Before](/api/files/1)\n![After](/api/files/2)";

    // Explicit before/after visual proof requests (including a UI task that ALSO cites an input screenshot).
    let explicit_ui_cases = [
        ("Polish Home cards (before & after screenshots)", "Polish Home cards and attach before & after screenshots."),
        ("Fix modal CSS layout", "Update `apps/ui/src/Modal.svelte` button spacing and include before/after visual proof."),
        (
            "Fix SwiftUI sidebar alignment",
            "Fix the sidebar misalignment shown in the screenshot and attach before/after screenshots.",
        ),
        ("Before and after navbar polish", "Polish navbar styling and spacing."),
        ("Visual cleanup of navbar", "Visual cleanup of navbar with before/after check."),
    ];
    for (t, q) in explicit_ui_cases {
        assert!(requests_before_after_visual(t, q), "missed requests_before_after_visual on ({t:?}, {q:?})");
        let err0 = check_task_outcome_alignment_with_policy(t, q, prose_only, "", "", false).unwrap();
        assert!(err0.contains("Before & After visual proof required"), "got: {err0}");
        let err1 = check_task_outcome_alignment_with_policy(t, q, single_shot, "", "", false).unwrap();
        assert!(err1.contains("Before & After visual proof required"), "got: {err1}");
        assert!(check_task_outcome_alignment_with_policy(t, q, valid_pair, "", "", false).is_none());
    }

    // Real UI edits with policy=true (including quality negations like "no yellow accents, no visual regressions"
    // and bug-symptom phrasing like "does not render", plus ground-truth edited UI file paths).
    let policy_ui_cases = [
        ("Redesign settings modal layout", "Tighten modal CSS spacing (no yellow accents, no visual regressions)."),
        ("Fix bug where modal does not render HTML cards", "Repair card layout rendering in `apps/ui/src/Modal.svelte`."),
        ("Fix responsive header typography", "Adjust typography spacing without breaking mobile layout."),
    ];
    for (t, q) in policy_ui_cases {
        assert!(is_ui_visual_task(t, q, ""), "missed is_ui_visual_task on ({t:?}, {q:?})");
        assert!(check_task_outcome_alignment_with_policy(t, q, prose_only, "", "", true).unwrap().contains("Before & After visual proof required"));
        assert!(check_task_outcome_alignment_with_policy(t, q, valid_pair, "", "", true).is_none());
    }

    // Ground-truth touched UI path triggers the gate even on a terse title with empty outcome_diff.
    assert!(is_ui_visual_task_with_touched("Fix issue", "fix spacing", "", &["apps/ui/src/Modal.svelte".into()]));
    assert!(check_task_outcome_alignment_with_policy_and_paths("Fix issue", "fix spacing", prose_only, "", "", &["apps/ui/src/Modal.svelte".into()], true).unwrap().contains("Before & After visual proof required"));
    assert!(check_task_outcome_alignment_with_policy_and_paths("Fix issue", "fix spacing", valid_pair, "", "", &["apps/ui/src/Modal.svelte".into()], true).is_none());

    // Non-UI backend/delivery forensic task must NOT demand Before/After screenshots when a sibling UI file leaks into diff/touched_paths.
    let deliv_t = "Diagnose and fix delayed prompt delivery causing older queued prompt to arrive late after newer prompt";
    let deliv_q = "and for this prompt i sent this a long time ago way before this rpompt why is it only now sending? fix this";
    let deliv_diff = "diff --git a/apps/ui/src/components/views/PromptTimeline.svelte b/apps/ui/src/components/views/PromptTimeline.svelte\n+++ b/apps/ui/src/components/views/PromptTimeline.svelte\n+const k = 1;\n";
    assert!(!is_ui_visual_task_with_touched(deliv_t, deliv_q, deliv_diff, &["apps/ui/src/components/views/PromptTimeline.svelte".into()]));
    assert!(check_task_outcome_alignment_with_policy_and_paths(deliv_t, deliv_q, "All 5 owner messages arrived in 2.1-5.3s; fixed premature ack in harness/cli/harness/. PromptTimeline.svelte renders timestamps below bubbles.", "", deliv_diff, &["apps/ui/src/components/views/PromptTimeline.svelte".into()], true).is_none());
    // Backend-worded title that explicitly targets a UI surface still requires Before/After screenshots.
    assert!(is_ui_visual_task_with_touched("Fix queued task row badge in sidebar", "sidebar badge stays stale", deliv_diff, &[]));
}

#[test]
fn passive_waiting_ml_keywords_are_opt_in_only() {
    use super::task_kind::check_passive_waiting_placeholder_with_config;
    use serde_json::json;

    let opt = [json!({"label": "Continue"})];
    for (why, need) in [
        ("Waiting for Colab", "Continue after Colab finishes"),
        ("Waiting on epoch 3", "Wait until epoch 3 completes"),
        ("Pending checkpoint", "Proceed after checkpoint is ready"),
        ("Notebook still running", "Waiting for notebook to finish"),
        ("H100 busy", "Waiting on H100 until free"),
    ] {
        assert!(check_passive_waiting_placeholder_with_config(why, need, &opt, &[], false, "").is_none(), "core default must not block ML keyword case: ({why:?}, {need:?})");
        assert!(check_passive_waiting_placeholder_with_config(why, need, &opt, &[], true, "").is_some(), "HIVE_PERSONAL_GATES=1 must block ML keyword case: ({why:?}, {need:?})");
    }
    assert!(check_passive_waiting_placeholder_with_config("Waiting on epoch 3", "Wait until epoch 3 completes", &opt, &[], false, "a100, epoch").is_some());
    assert!(check_passive_waiting_placeholder_with_config("Waiting on Colab", "Wait until Colab is free", &opt, &[], false, "colab").is_some());
    assert!(check_passive_waiting_placeholder_with_config("Waiting on Colab", "Wait until Colab is free", &opt, &[], false, "colab").unwrap().contains("gpu:<name>"));
    assert!(check_passive_waiting_placeholder_with_config("Waiting on compute pod", "Wait until compute pod is ready", &opt, &[], false, "compute pod").is_some());
    assert!(check_passive_waiting_placeholder_with_config("Waiting on epoch 3", "Wait until epoch 3 completes", &opt, &[], false, "tpu").is_none());
}
