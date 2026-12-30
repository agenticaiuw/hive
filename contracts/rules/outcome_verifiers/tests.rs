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
    assert!(check_visible_outcome_surface("", "<div>Preview</div>", "", "").is_none());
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
