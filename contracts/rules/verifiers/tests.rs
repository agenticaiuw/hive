use super::*;
use serde_json::json;
use std::path::Path;
use std::process::Command;

#[test]
fn color_luminance_works_accurately() {
    assert!(hex_relative_luminance("#0e0f12").unwrap() < 0.01);
    assert!(hex_relative_luminance("#ffffff").unwrap() > 0.99);
}

#[test]
fn html_surface_defaults_to_universal_safety_and_gates_aesthetics_by_policy() {
    let dark_clean = r#"<style>body{background:#0e0f12;color:#e6e8ec}a{color:#3b82f6}</style><div><span>Done</span> <span>2 tasks</span></div>"#;
    let light_and_select = r#"<style>@media (prefers-color-scheme: light){} body{background:#ffffff;color:#f5c542}</style><select><option>A</option></select><p>Tasks · Active</p>"#;
    assert!(check_html_surface(dark_clean).is_empty() && check_html_surface(light_and_select).is_empty());
    assert!(!check_html_surface(r#"<a href="javascript:alert(1)">x</a>"#).is_empty() && !check_html_surface(r#"<script>x()"#).is_empty() && !check_html_surface(r#"<base href="https://evil.example/">"#).is_empty() && !check_html_surface(r#"<script src="https://cdn.example.com/x.js"></script>"#).is_empty());
    let rules = vec![json!({"id":1,"active":1,"text":"Maintain dark-mode only UI, no light mode"}), json!({"id":2,"active":1,"text":"Never use default OS dropdowns or <select>"}), json!({"id":3,"active":1,"text":"Never concatenate labels with middle-dot separators"})];
    let errs = check_html_surface_with_policy(light_and_select, HtmlSurfacePolicy::from_rules(&rules));
    assert_eq!(errs.len(), 4, "got {errs:?}");
    let exempt = "<!-- @rule-exempt:R2 -->\n<select><option>A</option></select><p>Tasks · Active</p>";
    assert!(check_html_surface_with_policy(exempt, HtmlSurfacePolicy::from_rules(&rules)).is_empty());
}

#[test]
fn auto_compiler_compiles_common_rules_and_excludes_bespoke_personal_kinds() {
    assert_eq!(compile_verifier_for_rule("Never use git worktrees").unwrap().0, "cmd_guard");
    assert_eq!(compile_verifier_for_rule("Maintain dark-mode only UI, no light mode").unwrap().0, "css_dark_mode");
    assert_eq!(compile_verifier_for_rule("Never concatenate labels with middle-dot separators").unwrap().0, "diff_ban");
    assert_eq!(compile_verifier_for_rule("Never use default OS dropdowns or <select>").unwrap().0, "no_native_dropdown");
    assert!(compile_verifier_for_rule("No yellow accents anywhere").is_none());
    assert!(compile_verifier_for_rule("Never frame proposals as arbitrary 3-layer or 4-layer taxonomies.").is_none());
}

#[test]
fn outcome_hygiene_and_footprints_cover_hidden_images_inverted_details_and_globs() {
    assert!(check_outcome_hygiene("Installed font and opened sample.").is_none() && check_outcome_hygiene("Updated rules parser cleanly.\n<details><summary>Details</summary>Verified edge cases.</details>").is_none());
    let good = format!("Installed font and verified live render.\n\n![Live preview](/api/files/preview.png)\n\n<details><summary>Details</summary>\n{}\n</details>", "verified build artifact hash path line ".repeat(25));
    assert!(check_outcome_hygiene(&good).is_none());
    assert!(check_outcome_hygiene("Done.\n<details><summary>Details</summary>![Render](/api/files/preview.png)</details>").unwrap().contains("Do not hide screenshots or images"));
    assert!(check_outcome_hygiene("Done.\n<DETAILS><summary>Render</summary><img src=\"/api/files/preview.png\"></DETAILS>").unwrap().contains("Do not hide screenshots or images"));
    let inverted = format!("{}\n<details><summary>Details</summary>Four short bullets.</details>", "Verbose narrative setup sentence explaining every minor detail ".repeat(14));
    assert!(check_outcome_hygiene(&inverted).unwrap().contains("Outcome is inverted"));
    assert!(check_outcome_hygiene("Example:\n```md\n<details><summary>Ex</summary>![a](/api/files/x.png)</details>\n```").is_none());
    assert!(footprints_overlap("src/**/*.rs", "src/sub") && !footprints_overlap("cloud/server/api/*.rs", "cloud/server/api/readme.md") && footprints_overlap("src/api/{a,b}.ts", "src/api/{b,c}.ts") && !footprints_overlap("src/api/{a,b}.ts", "src/api/{c,d}.ts") && footprints_overlap("src/api/foo_*.rs", "src/api/*_test.rs") && !footprints_overlap("src/api/*.rs", "src/api/*.md"));
    assert!(!footprints_overlap("src/**/*.rs", "src/sub/*.md") && footprints_overlap("deploy", "deploy:prod") && footprints_overlap("deploy:*", "deploy:staging") && !footprints_overlap("deploy:staging", "deploy:prod") && footprints_overlap("schema", "schema:users") && !footprints_overlap("schema:tasks", "schema:users"));
    assert!(!footprints_overlap("**", "deploy:prod") && !footprints_overlap("*", "gpu:colab") && !footprints_overlap(".", "device:mac") && !footprints_overlap("**/*", "lock:db") && !footprints_overlap("src/**", "colab:a100"));
    assert!(check_unmet_owner_prereq("Route supports STRIPE_SECRET_KEY (gracefully falling back to the $3 link until the secret is added).").is_some() && check_unmet_owner_prereq("STRIPE_SECRET_KEY is not yet set in Worker secrets — run `npx wrangler secret put STRIPE_SECRET_KEY`.").is_some() && check_unmet_owner_prereq("Built webhook handler; you will need to add WEBHOOK_SECRET in dashboard env vars.").is_some());
    assert!(check_unmet_owner_prereq("Verified live multi-currency checkout after owner added STRIPE_SECRET_KEY to the Worker.").is_none() && check_unmet_owner_prereq("Added completion gate verifier that blocks done=true when a secret is not yet set.").is_none() && check_unmet_owner_prereq("All unit tests pass and UI layout is verified.").is_none());
    assert!(check_manual_browser_punt("Toggle SEPA Debit and Apple Pay ON inside your Stripe Dashboard (`https://dashboard.stripe.com/settings/payment_methods`) — we do not have your Stripe login.") && check_manual_browser_punt("Clarify Stripe Payment Methods toggle requires owner Stripe Dashboard action") && check_manual_browser_punt("Please open Cloudflare Dashboard and configure the DNS record"));
    assert!(!check_manual_browser_punt("Attempted browser_open on dashboard.stripe.com — blocked by Stripe 2FA Passkey verification.") && !check_manual_browser_punt("Stripe Activate Payments needs your SSN last-4 and bank account routing number for KYC.") && !check_manual_browser_punt("Review Calm Rail v3 in Workspace and choose whether to implement it.") && !check_manual_browser_punt("Approve deploying staging build to production."));
}

#[test]
fn extract_untracked_deferred_items_catches_roadmap_labels_and_conditionals() {
    let got = extract_untracked_deferred_items("Shipped ingestion and verified 48 tests.\n\n### Saved Future Roadmap (Deferred)\n1. Build Parquet export pipeline for nightly snapshots\n2. Train distilled reranker once 30 days of logs accumulate\n3. Add multi-region backup sync\n- **Later:** Publish benchmark report and dataset paper\n");
    assert_eq!(got.len(), 4, "got {got:?}");
    assert!(got[0].contains("Parquet export") && got[1].contains("distilled reranker") && got[2].contains("multi-region") && got[3].contains("benchmark report"));
    assert!(extract_untracked_deferred_items("Shipped.\n\n### Saved Future Roadmap (Deferred)\n1. Build Parquet export (#10)\n2. Train distilled reranker (#11)\n3. Add multi-region sync (#12)\n- **Later:** Publish paper (`#13`)\n").is_empty());
    assert_eq!(extract_untracked_deferred_items("Done.\n- **Later:** Export Parquet dataset + paper\n"), vec!["Export Parquet dataset + paper"]);
    assert!(extract_untracked_deferred_items("Done.\n- **Later:** Export Parquet dataset + paper (#14)\n").is_empty());
    assert_eq!(extract_untracked_deferred_items("Shipped.\n- Once nightly telemetry accumulates, train the ranking model.\n- After the backfill finishes, drop the legacy table.\n").len(), 2);
    assert!(extract_untracked_deferred_items("Shipped.\n- Once nightly telemetry accumulates, train the ranking model (#15).\n").is_empty());
    assert_eq!(extract_untracked_deferred_items("Noted for later: add dark-mode histogram overlay."), vec!["add dark-mode histogram overlay."]);
    assert_eq!(extract_untracked_deferred_items("Saved for a later pass — add dark-mode histogram overlay.").len(), 1);
    assert!(extract_untracked_deferred_items("Saved for a later pass (#16).").is_empty());
    assert_eq!(extract_untracked_deferred_items("<details><summary>Saved Future Roadmap (Deferred)</summary>\n1. Add streaming compression\n</details>\n- Verified all 48 tests\n"), vec!["Add streaming compression"]);
    assert_eq!(extract_untracked_deferred_items("### Deferred Items\n- Add webhook retries\n\n### Verification\n- Verified 12 tests\n"), vec!["Add webhook retries"]);
    for ok in ["Fixed bug, verified 48 tests.", "Added deferred-work completion gate that blocks untracked items.", "No deferred items remain.", "Nothing deferred.", "Fixed deferred bug in hydration.", "Implemented deferred loading for off-screen cards.", "Verified the banner auto-closes once the download finishes.", "Fixed race condition after worker finishes.", "Updated scheduler so waiting tasks unblock once upstream completes.", "### Deferred Items\nNone.\n", "Example:\n```md\n### Saved Future Roadmap (Deferred)\n1. Export Parquet dataset\n- **Later:** Publish paper\n```\n", "Docs mention `Later: Export Parquet dataset` and `Saved Future Roadmap (Deferred)` syntax.", "<details><summary>Details</summary>\n- Verified 48 tests\n</details>"] {
        assert!(extract_untracked_deferred_items(ok).is_empty(), "false positive on {ok:?}");
    }
}

#[test]
fn dangling_review_pointer_catches_broken_backrefs_and_allows_inline_or_linked_drafts() {
    let stub = "1. First grant submitted. 2. Remaining items ready below. (See full Drafts A–C and Researcher Drafts 1–3 in the prior grant report above — ready to submit as soon as you approve.)";
    assert!(check_dangling_review_pointer(stub, "", false).unwrap().contains("Task Detail view renders ONLY"));
    assert!(check_dangling_review_pointer("See prior report for full text.", "", false).is_some() && check_dangling_review_pointer("Details are in my previous message.", "", false).is_some());
    assert!(check_dangling_review_pointer("", "Review the drafts above and confirm submission.", false).unwrap().contains("complete reviewable drafts/details inline"));
    assert!(check_dangling_review_pointer("Short summary.", "Approve the email draft below.", false).is_some());
    let full = format!("### Draft A\n{}\n\n### Draft B\n{}", "Complete grant narrative covering project scope, budget, and milestones. ".repeat(4), "Complete research proposal text ready for submission. ".repeat(3));
    assert!(check_dangling_review_pointer(&full, "Review the full drafts right above and confirm submission.", false).is_none());
    assert!(check_dangling_review_pointer("See [prior grant report](hive://task/42) for Drafts A–C.", "Review the prior report and approve.", false).is_none());
    assert!(check_dangling_review_pointer("Attached [draft PDF](/api/files/12).", "Review the draft report above.", false).is_none());
    for (out, prm) in [("", "Checked db.rs. Use SQLite or Postgres?"), ("", "Which layout do you prefer?"), ("", "Pick an option below to approve the plan."), ("Added verifier that blocks dangling review pointers like 'see prior report above'.", ""), ("```\nSee full Drafts A–C in the prior grant report above\n```", ""), ("Fixed a regression from the previous update.", "")] {
        assert!(check_dangling_review_pointer(out, prm, false).is_none(), "false positive on ({out:?}, {prm:?})");
    }
}

#[test]
fn browser_punt_generalizes_domains_and_blocks_untried_sso_before_captcha_excuse() {
    assert_eq!(extract_url_hosts("Visit https://portal.example.org/acc/l or `dash.example.com`, ignore verifiers.rs and team@example.com"), vec!["portal.example.org", "dash.example.com"]);
    assert!(check_manual_browser_punt("Please sign into portal.example.org in Safari to complete setup."));
    let sso_punt = "I opened portal.example.org in Safari — sign in with Google SSO or password + reCAPTCHA.";
    assert!(check_manual_browser_punt_with_sso(sso_punt, true));
    assert!(!check_manual_browser_punt_with_sso(sso_punt, false));
    assert!(!check_manual_browser_punt_with_sso("Google SSO on portal.example.org hit Passkey / 2FA verification.", true));
    assert!(!check_manual_browser_punt_with_sso("Application on portal.example.org needs SSN and bank routing number for KYC.", true));
    assert!(!check_manual_browser_punt("Should we use https://portal.example.org as the staging endpoint?"));
    let els = "[1] input \"Email\"\n[2] button \"Submit\"\n[3] link \"Google Privacy Policy\"\n[6] button \"google signin\"\n[7] a \"Login/Register with Google\"\n[8] button \"Continue with GitHub\"\n[9] button \"Sign in with Apple\"\n";
    assert_eq!(extract_sso_buttons_from_elements(els), vec!["google signin", "Login/Register with Google", "Continue with GitHub", "Sign in with Apple"]);
}

#[test]
fn repo_rules_json_scoped_filters_violations_to_subagent_files() {
    let dir = std::env::temp_dir().join(format!("hive-rules-scoped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success(), "git {a:?} failed");
    git(&["init", "-q"]); git(&["config", "user.email", "test@example.com"]); git(&["config", "user.name", "Test"]);
    std::fs::write(dir.join("rules.json"), r#"{"version":1,"rules":[{"id":"demo.no-todo","severity":"block","summary":"No banned token","when":{"events":["stop"],"diff_glob":"**/*.rs"},"check":{"kind":"diff_ban","added_literals":["FORBIDDEN_TOKEN"]}}]}"#).unwrap();
    std::fs::write(dir.join("src/good.rs"), "pub fn ok() -> i32 { 1 }\n").unwrap();
    std::fs::write(dir.join("src/sibling.rs"), "pub fn sib() -> i32 { 2 }\n").unwrap();
    git(&["add", "."]); git(&["commit", "-q", "-m", "init"]);
    std::fs::write(dir.join("src/good.rs"), "pub fn ok() -> i32 { 42 }\n").unwrap();
    std::fs::write(dir.join("src/sibling.rs"), "pub fn sib() -> i32 { /* FORBIDDEN_TOKEN */ 2 }\n").unwrap();
    let unscoped = check_repo_rules_json(&dir, "HEAD");
    assert_eq!((unscoped.len(), unscoped[0].file.as_str()), (1, "src/sibling.rs"));
    assert!(check_repo_rules_json_scoped(&dir, "HEAD", &["src/good.rs".into()]).is_empty());
    let sib_only = check_repo_rules_json_scoped(&dir, "HEAD", &[dir.join("src/sibling.rs").to_string_lossy().into_owned()]);
    assert_eq!((sib_only.len(), sib_only[0].rule_id.as_str()), (1, "demo.no-todo"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn task_outcome_alignment_and_single_instance_generalization_helpers() {
    assert!(check_task_outcome_alignment("Capture screenshots of settings modal", "capture screenshots of settings", "Updated settings modal and verified layout.", "", "").unwrap().contains("visual proof"));
    assert!(check_task_outcome_alignment("Capture screenshots of settings modal", "capture screenshots of settings", "Captured settings modal.\n\n![Settings](/api/files/42)", "", "").is_none());
    assert!(check_task_outcome_alignment("Render preview for billing card", "render preview", "Rendered preview widget.", "<div>card</div>", "").is_some());
    assert!(check_task_outcome_alignment("Capture screenshot", "take a screenshot", "Example: `![fake](/api/files/1)`", "", "").is_some());
    for bad in ["", "Done.", "Completed.", "Fixed.", "All set.", "Bug fixed cleanly."] { assert!(check_task_outcome_alignment("Fix query planner latency bug", "fix query planner latency bug", bad, "", "").is_some(), "expected rejection for {bad:?}"); }
    for ok in ["Done", "Done.", "Updated.", "Renamed."] { assert!(check_task_outcome_alignment("Rename sidebar label to Sessions", "rename sidebar label to Sessions", ok, "", "").is_none(), "expected concise Done allowed for {ok:?}"); }
    assert!(check_task_outcome_alignment("Rename sidebar label to Sessions", "rename sidebar label to Sessions", "", "", "").is_some());
    assert!(check_task_outcome_alignment("Why did sync fail?", "why did sync fail?", "Done", "", "").unwrap().contains("generic filler"));
    assert!(check_task_outcome_alignment("Design caching layer", "design caching strategy", "Done.", "", "").unwrap().contains("generic filler"));
    assert!(check_task_outcome_alignment("Edit db", "edit", "ok", "", "").is_none() && check_task_outcome_alignment("Fix sidebar width", "fix sidebar width", "Fixed sidebar width.", "", "").is_none() && check_task_outcome_alignment("Is latency regression fixed?", "check latency regression across runs", "Yes — 42ms p99 across 3 runs.", "", "").is_none());
    assert!(check_task_outcome_alignment("Fix OAuth token refresh deadlock in mobile sync worker", "oauth token refresh deadlock", "Updated the footer color palette and deployed CSS changes to staging.", "", "").unwrap().contains("does not appear to address"));
    assert!(check_task_outcome_alignment("Fix OAuth token refresh deadlock in mobile sync worker", "oauth token refresh deadlock", "Resolved token refreshing lock contention in the mobile worker queue.", "", "").is_none() && check_task_outcome_alignment("Fix OAuth token refresh deadlock in mobile sync worker", "oauth token refresh deadlock", "Applied unified diff patch across affected modules.", "", "--- a/auth.rs\n+++ b/auth.rs\n").is_none());
    assert_eq!((detect_single_instance_defect("Fix wrong pronunciation audio for entry #42", "pronunciation sounds wrong"), detect_single_instance_defect("Generated description for product record is garbled", "bad generated description"), detect_single_instance_defect("Validation rule rejects valid phone number", "filter rule mismatch"), detect_single_instance_defect("Dataset record #19 has wrong entity label", "wrong entity label in eval"), detect_single_instance_defect("Glyph rendering clipped on card modal", "glyph clipped on modal"), detect_single_instance_defect("Summarize Q3 roadmap", "summarize milestones"), detect_single_instance_defect("Add dark mode toggle", "add toggle")), (Some("upstream_generator"), Some("upstream_generator"), Some("algorithmic_rule"), Some("data_or_model_eval"), Some("shared_ui_surface"), None, None));
    assert!(check_single_item_hardcode_diff("diff --git a/src/render.ts b/src/render.ts\n+++ b/src/render.ts\n@@ -10,0 +11,3 @@\n+if (entry.slug === \"record-42\") {\n+  return \"custom override\";\n+}\n").unwrap().contains("single-item special-case hardcode"));
    assert!(check_single_item_hardcode_diff("diff --git a/src/render.test.ts b/src/render.test.ts\n+++ b/src/render.test.ts\n@@ -1,0 +2,2 @@\n+if (entry.slug === \"record-42\") { assert(true); }\n").is_none() && check_single_item_hardcode_diff("diff --git a/src/render.ts b/src/render.ts\n+++ b/src/render.ts\n@@ -1,0 +2,2 @@\n+if (status === \"done\") { return true; }\n").is_none());
    assert!(check_task_outcome_alignment("Redesign settings modal", "Redesign settings modal and visually verify on desktop and mobile", "Updated settings modal CSS and layout spacing.", "", "").unwrap().contains("visual proof"));
    assert!(check_task_outcome_alignment("UI cleanup for Home cards", "Clean up Home card spacing and include UI screenshots", "Cleaned up Home card padding and borders.", "", "").unwrap().contains("visual proof"));
    assert!(check_task_outcome_alignment("Visual cleanup of navbar", "Visual cleanup of navbar with before/after check", "Refined navbar spacing and divider styling.", "", "").unwrap().contains("visual proof"));
    assert!(check_task_outcome_alignment("Redesign settings modal", "Redesign settings modal and visually verify", "Redesigned settings modal.\n\n![Modal](/api/files/9)", "", "").is_none());
    assert!(check_task_outcome_alignment("Add /api/screenshots upload endpoint", "Build screenshot upload REST API endpoint and verify HTTP 200", "Added POST /api/screenshots handler and unit tests pass.", "", "").is_none());
    assert!(check_task_outcome_alignment("Refactor SQL migration schema", "Clean up database schema migration layout", "Refactored schema migration cleanly.", "", "").is_none());
    assert!(check_task_outcome_alignment(
        "Add Real-Time Implicit Preference Detection in Workers & Orchestrator",
        "Implement implicit workflow preference detection in cloud/rules/verifiers.rs and cloud/server/hive/planner.rs. Match prompts like \"show screenshots before building\", \"render a preview frame\", or \"run visual verification before shipping\". Run cargo test.",
        "Added implicit preference detection in verifiers.rs and planner.rs; all tests pass.",
        "", ""
    ).is_none());
    assert!(check_task_outcome_alignment(
        "Harden Rust scheduler verifier",
        "Fix requests_visual_deliverable false positives on visual proof check in cloud/rules/verifiers.rs.\nRules (cite [R<id>]):\n- R99 Include screenshots for UI changes",
        "Updated requests_visual_deliverable to ignore backend tasks and quoted examples.",
        "", ""
    ).is_none());
    assert!(check_outcome_hygiene("Done.\n<details><summary>Details</summary><video src=\"/api/files/demo.mp4\"></video></details>").unwrap().contains("Do not hide screenshots or images"));
    assert!(check_outcome_hygiene("Done. See details below.\n<details><summary>Details</summary>The scheduler skipped active checks because the grace period hid excess working tasks for three minutes.</details>").unwrap().contains("Do not hide primary answers"));
    assert!(check_outcome_hygiene("Updated scheduler.\n<details><summary>Root cause</summary>Root cause: grace period skipped excess working tasks.</details>").unwrap().contains("Do not hide primary answers"));
    assert!(check_outcome_hygiene_for_task("Diagnose why huge uncommitted trees accumulated and enforce atomic commits", "why did huge uncommitted trees keep accumulating?", "Diagnosed uncommitted trees and enforced atomic commits.").unwrap().contains("hollow diagnosis/fix"));
    assert!(check_outcome_hygiene_for_task("Why did subagent #42 drop?", "explain why #42 was dropped", "Updated the visual verifier and added a unit test.").unwrap().contains("missing a concrete root cause"));
    assert!(check_outcome_hygiene_for_task("Diagnose why huge uncommitted trees accumulated and enforce atomic commits", "why did huge uncommitted trees keep accumulating?", "Root cause: neither the harness nor server checked dirty file counts on stop/end_turn, so edits accumulated without checkpoints. Fix: added dirty-file commit guards (6/10/15 thresholds) in verifiers.rs, gates.rs, and hook_state.rs.").is_none());
}

#[test]
fn durable_rule_cue_and_dirty_commit_reminder_helpers() {
    assert_eq!(detect_durable_rule_cue("From now on always use bun instead of npm"), Some("from now on"));
    assert_eq!(detect_durable_rule_cue("Message from owner: [Image 1: /tmp/a.png]\nMake it a rule: never ship unverified edits"), Some("make it a rule"));
    assert_eq!(detect_durable_rule_cue("Never push directly to main without asking"), Some("never"));
    assert_eq!(detect_durable_rule_cue("Make sure you always run clippy before closing"), Some("make sure ... always"));
    assert_eq!(detect_durable_rule_cue("Use dark mode by default"), Some("by default"));
    assert_eq!(detect_durable_rule_cue("Why does it always fail on cold start?"), None);
    assert_eq!(detect_durable_rule_cue("Bug where the hook never fires on retry"), None);
    assert_eq!(detect_durable_rule_cue("Never mind, keep the existing layout"), None);
    assert_eq!(detect_durable_rule_cue("<system_message>always check</system_message>"), None);
    assert_eq!(detect_durable_rule_cue("Check ```\nalways = true\n``` in config"), None);
    let thresh = crate::bloat::DIRTY_FILE_COMMIT_THRESHOLD;
    assert!(format_commit_reminder(thresh - 1, thresh).is_none());
    assert!(format_commit_reminder(thresh, thresh).unwrap().contains(&format!("{thresh} uncommitted files in workspace")));
    assert_eq!(git_dirty_file_count(Path::new("/nonexistent-hive-dir-xyz")), 0);
}

#[test]
fn implicit_workflow_preference_archetypes_negatives_and_stems() {
    for (p, exp) in [("show me some images first before building", "visual_preview_before_build"), ("give me mockups before coding", "visual_preview_before_build"), ("let me see a preview frame before rendering", "visual_preview_before_build"), ("Message from owner: [Image 1: /tmp/a.png]\nCould you share a plan before editing the service?", "plan_before_edit"), ("show me architecture options before refactoring", "plan_before_edit"), ("let me review the draft before sending", "draft_before_send"), ("share a preview before publishing the release", "draft_before_send"), ("give me brief bullet points with a TL;DR first", "concise_structured_output"), ("keep responses concise without walls of text", "concise_structured_output"), ("run tests and lint before marking done", "verify_before_done"), ("do a visual check before shipping", "verify_before_done"), ("compare options and explain tradeoffs before choosing", "explain_tradeoffs"), ("list pros and cons for both approaches", "explain_tradeoffs")] { assert_eq!(detect_implicit_workflow_preference(p).map(|c| c.kind), Some(exp), "{p:?}"); }
    for neg in ["broken image on the dashboard", "why does preview fail to load?", "error when rendering thumbnail", "failed to load wireframe asset", "doesn't load mockup properly", "bug where screenshot hangs", "<system_message>show mockups before building</system_message>", "Check snippet:\n```\nshow mockups before building\n```", "short msg", "never mind, skip the preview"] { assert_eq!(detect_implicit_workflow_preference(neg), None, "false positive on {neg:?}"); }
    assert_eq!(extract_workflow_directive_stem("show me some color palettes first"), extract_workflow_directive_stem("give me color palettes first"));
    for (p, exp) in [("prefer compact tables over wide cards", Some("compact tables wide cards")), ("use parquet instead of csv for exports", Some("parquet csv exports")), ("keep summaries minimal and clean", Some("summaries minimal clean")), ("run benchmarks before rendering final animations", Some("benchmarks rendering final animations")), ("show me typography samples from /tmp/fonts/demo.ttf 123 first", Some("typography samples")), ("broken image on dashboard", None), ("<system_message>show me palettes first</system_message>", None)] { assert_eq!(extract_workflow_directive_stem(p).as_deref(), exp, "{p:?}"); }
}
