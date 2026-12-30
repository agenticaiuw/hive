use super::*;
use serde_json::json;

use proptest::prelude::*;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn mk_git_temp(tag: &str) -> std::path::PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("hive-rules-{tag}-{}-{n}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let st = Command::new("git").args(["-C", &root.to_string_lossy(), "init", "-q"]).status().unwrap();
    assert!(st.success());
    root
}

fn git_cmd(root: &Path, args: &[&str]) {
    let st = Command::new("git").arg("-C").arg(root).args(args).status().unwrap();
    assert!(st.success(), "git {args:?} failed");
}

#[test]
fn bloat_guard_allows_clean_modular_files_and_blocks_staged_or_suppressed_bloat() {
    assert!(bloat::is_over_budget(20_000, 10_000, true));
    assert!(!bloat::is_over_budget(20_000, 20_000, true));
    let root = mk_git_temp("bloat");
    std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    git_cmd(&root, &["add", "."]);
    git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(40_000)).unwrap();
    assert!(bloat_report(&root.to_string_lossy()).is_some());
    std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(310)).unwrap();
    assert!(bloat_report(&root.to_string_lossy()).is_none());

    std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(360)).unwrap();
    git_cmd(&root, &["add", "src/module.rs"]);
    assert!(bloat_report_staged(&root.to_string_lossy()).is_some());
    assert!(bloat_report(&root.to_string_lossy()).is_some());

    std::fs::write(root.join("src/module.rs"), format!("{}\npub fn dead() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
    git_cmd(&root, &["add", "src/module.rs"]);
    assert!(bloat_report_staged(&root.to_string_lossy()).unwrap().contains("dead-code suppression"));
    assert!(bloat_report(&root.to_string_lossy()).unwrap().contains("dead-code suppression"));

    std::fs::write(root.join("src/module.rs"), "pub fn clean() {}\n").unwrap();
    git_cmd(&root, &["add", "src/module.rs"]);
    for (rel, body) in [
        ("src/ui.ts", format!("// {}\nexport const x = 1;\n", concat!("@ts", "-ignore"))),
        ("src/all.tsx", format!("// {}\nexport const y = 2;\n", concat!("@ts", "-nocheck"))),
        ("src/app.js", format!("// {}\nconsole.log(1);\n", concat!("eslint", "-disable-next-line"))),
        ("src/mod_a.py", format!("x = 1  {}\n", concat!("# type:", " ignore"))),
        ("src/mod_b.py", format!("y = 2  {}\n", concat!("# ", "noqa"))),
    ] {
        std::fs::write(root.join(rel), &body).unwrap();
        assert!(bloat_report(&root.to_string_lossy()).is_some(), "untracked {rel} must block");
        git_cmd(&root, &["add", rel]);
        assert!(bloat_report_staged(&root.to_string_lossy()).is_some(), "staged {rel} must block");
        git_cmd(&root, &["reset", "-q", "--", rel]);
        std::fs::remove_file(root.join(rel)).unwrap();
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn scans_rule_refs_orphans_globs_citations_and_intent_audit() {
    let root = mk_git_temp("scan");
    for i in 0..10 {
        let tag = if i == 0 { format!("// {}R1 keep fast\n// {}R99 old\n", concat!("@hive-rule", ":"), concat!("@hive-rule", ":")) } else { String::new() };
        std::fs::write(root.join(format!("src/f{i}.rs")), format!("{tag}pub fn f{i}() {{}}\n")).unwrap();
    }
    std::fs::write(root.join("src/hack.rs"), format!("{}\nfn unused() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
    std::fs::write(root.join("src/app.js"), format!("// {}\nconsole.log(1);\n", concat!("eslint", "-disable-next-line"))).unwrap();
    std::fs::write(root.join("src/huge.txt"), "line\n".repeat(2005)).unwrap();
    std::fs::write(root.join("README.md"), "# Demo\nTODO: remove stale note\n").unwrap();
    git_cmd(&root, &["add", "."]);
    git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    let rules = vec![
        json!({"id": 1, "active": 1, "scope": "", "text": "Keep fast", "when_json": "{\"path_glob\":\"src/*.rs\"}"}),
        json!({"id": 99, "active": 0, "scope": "", "text": "Old rule"}),
    ];
    let (refs_map, orphans) = scan_rule_refs(&root.to_string_lossy(), &rules);
    let r1_refs = refs_map.get(&1).unwrap();
    assert_eq!(r1_refs.iter().filter(|x| x["kind"] == "tag").count(), 1);
    assert_eq!(r1_refs.iter().filter(|x| x["kind"] == "glob").count(), 8, "glob hits capped at 8");
    assert_eq!(orphans.len(), 1);
    assert_eq!((orphans[0]["rule_id"].as_i64(), orphans[0]["reason"].as_str()), (Some(99), Some("inactive rule")));
    assert_eq!(extract_rule_citations("Applied [R1] and verified [R42] ([R1] again) and [r7][R9]"), vec![1, 42, 7, 9]);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn workspace_pins_survive_ranking_but_respect_conditions() {
    let rules = vec![
        json!({"id":1,"text":"Ordinary","utility":1.0}),
        json!({"id":2,"text":"Essential","when_json":r#"{"pin_workspace":true}"#,"unused_noise":true}),
        json!({"id":3,"when":{"pin_workspace":true,"event":"stop"}}),
        json!({"id":4,"when":{"pin_workspace":true,"path_glob":"*.rs"}}),
        json!({"id":5,"when":{"pin_workspace":true},"check_cmd":"true"}),
        json!({"id":6,"when":{"pin_workspace":true,"keywords":["other"]}}),
    ];
    for event in ["session_start", "after_compact", "task_start"] {
        let (_, ids) = select_context_rules(&rules, event, "/repo", "", true, 1);
        assert_eq!(ids, [2, 1]);
    }
    assert!(workspace_pins(&rules, "", "task_start", "").is_empty() && workspace_pins(&rules, "/repo", "before_edit", "") == [&rules[1]]);
    let dr = vec![json!({"id":10,"scope":"","text":"Follow the Bitter Lesson","when_json":r#"{"pin_workspace":true}"#}), json!({"id":11,"scope":"","text":"Before shipping any new or redesigned UI, inspect a screenshot and run a review pass","when_json":r#"{"pin_workspace":true,"category":"ui"}"#}), json!({"id":12,"scope":"","text":"For Mac computer control, keep virtual displays closed","when_json":r#"{"pin_workspace":true,"category":"mac_control"}"#})];
    assert_eq!((workspace_pins(&dr, "/repo/demo_app", "task_start", "GPU Strategy A scale-up").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), workspace_pins(&dr, "/repo/demo_app", "task_start", "Design demoapp.example dashboard").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), match_jit_rules(&dr, "/repo/demo_app/index.html", "edit_file", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), match_jit_rules(&dr, "/repo/demo_app/train.py", "edit_file", "", "").len()), (vec![10], vec![10, 11], vec![11], 0)); }

#[test]
fn negative_guardrails_never_starve_and_rank_by_prompt_relevance() {
    assert_eq!(
        infer_enforcement_mode("For any communication on the owner's behalf, give feedback only. Never compose or rewrite even one sentence.", ""),
        "negative_guardrail"
    );
    assert_eq!(infer_enforcement_mode("Prefer concise lists in dashboards.", ""), "active_guidance");
    let mut rules: Vec<Value> = (1..=14).map(|i| json!({
        "id": i, "scope": "", "utility": 0.95,
        "text": format!("High-utility UI guidance rule #{i} with lots of formatting detail to consume character budget easily across layouts"),
    })).collect();
    rules.push(json!({
        "id": 28, "scope": "", "utility": 0.05, "unused_noise": true,
        "text": "For any communication on the owner's behalf, give feedback and suggestions only. Never compose or rewrite even one sentence, including in emails, announcements, or newsletters.",
    }));
    rules.push(json!({
        "id": 27, "scope": "", "utility": 0.04,
        "text": "Never send any email or message as the owner without explicit owner approval.",
    }));
    let (out, ids) = select_context_rules(
        &rules, "task_start", "",
        "send the same announcement I sent to Discord through our email Google group",
        true, 1400,
    );
    assert!(ids.contains(&28) && ids.contains(&27), "negative guardrails must never starve behind 14 high-utility rules: {ids:?}");
    assert_eq!(ids[0], 28, "prompt-matching communication guardrail must rank first on email announcement prompt: {ids:?}");
    assert!(out.contains("Never compose or rewrite even one sentence"));

    // Multibyte UTF-8 / CJK prompts must never panic on byte-index slicing and must score matching rules first.
    let cjk_rules = vec![
        json!({"id": 1, "scope": "", "text": "General baseline guidance"}),
        json!({"id": 2, "scope": "", "text": "白雲 整理白雲筆記與台灣旅遊計畫 café 優先確認行程"}),
    ];
    let (cjk_out, cjk_ids) = select_context_rules(
        &cjk_rules, "session_start", "", "白雲 整理白雲筆記與台灣旅遊計畫 café ☁️", true, 900,
    );
    assert_eq!(cjk_ids.first().copied(), Some(2), "CJK prompt-matching rule must rank first: {cjk_ids:?}");
    assert!(cjk_out.contains("整理白雲筆記與台灣旅遊計畫"));
}

#[test]
fn precision_globs_jit_triggers_stopword_filtering_and_one_way_guards() {
    assert!(glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "product-design/web/index.html"));
    assert!(glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "automation/desktop/mac/Pages.swift"));
    assert!(!glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "cloud/server/db.rs"));
    assert!(glob_matches("*Pages.swift|*index.html|*HiveIDE.cs", "automation/desktop/mac/Pages.swift"));
    assert!(!glob_matches("*Pages.swift|*index.html|*HiveIDE.cs", "automation/desktop/mac/VoiceEngine.swift"));

    let rules = vec![
        json!({"id":1,"scope":"","text":"Always use CLI subscription logins"}),
        json!({"id":2,"scope":"","text":"Pointing hand cursor","when_json":r#"{"path_glob":"**/*.{html,css,swift}"}"#}),
        json!({"id":3,"scope":"","text":"Use Opus 5.5 for UI design","when_json":r#"{"event":"on_prompt|session_start","keywords":["ui","design"]}"#}),
        json!({"id":4,"scope":"","text":"Attribute agent on outreach emails","when_json":r#"{"tool_glob":"*send_email*|*reply*"}"#}),
        json!({"id":5,"scope":"","text":"Block reels on instagram","when_json":r#"{"domain":"instagram.com|tiktok.com"}"#}),
        json!({"id":6,"scope":"","text":"Build exactly what owner said (hey hive wake word)"}),
        json!({"id":7,"scope":"","text":"Use CSS text-wrap balance","when_json":r#"{"workspace_only":true}"#}),
    ];
    let (s_out, s_ids) = select_context_rules(&rules, "session_start", "/repo", "", true, 900);
    assert!(s_ids.contains(&1) && s_ids.contains(&7) && !s_ids.contains(&2) && !s_ids.contains(&3) && !s_ids.contains(&4) && !s_ids.contains(&5));
    assert!(s_out.contains("JIT/extra rules"));
    let (_, blank_ids) = select_context_rules(&rules, "session_start", "", "", true, 900);
    assert!(blank_ids.contains(&1) && !blank_ids.contains(&7), "workspace_only rule leaked into blank personal chat: {blank_ids:?}");

    let (_, junk_ids) = select_context_rules(&rules, "on_prompt", "/repo", "what is this hive task rule?", false, 400);
    assert!(junk_ids.is_empty(), "generic prompt falsely matched rules: {junk_ids:?}");

    let (_, ui_ids) = select_context_rules(&rules, "on_prompt", "/repo", "redesign the UI layout", false, 400);
    assert_eq!(ui_ids, vec![3]);

    assert_eq!(match_jit_rules(&rules, "web/index.html", "edit_file", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![2]);
    assert_eq!(match_jit_rules(&rules, "", "send_email", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![4]);
    assert_eq!(match_jit_rules(&rules, "", "browser_open", "", "www.instagram.com").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![5]);

    assert!(is_one_way_shell("killall HiveIDE").is_some());
    assert!(is_one_way_shell("killall HiveIDE && open -g -a /Applications/Hive.app --args --background").is_some());
    assert!(is_one_way_shell("open -g -n /Applications/Hive.app --args --replace --background").is_some());
    assert!(is_one_way_shell("cp -R target/Hive.app /Applications/Hive.app").is_some());
    assert!(is_one_way_shell("sh automation/desktop/package.sh mac-install target/Hive.app /Applications/Hive.app").is_some());
    assert!(is_one_way_shell("sh automation/desktop/package.sh mac-install --if-closed target/Hive.app /Applications/Hive.app").is_none());
    // Discarding temporary files, regenerable caches/build dirs, and quoted grep mentions must NOT trigger destructive shell approvals.
    assert!(destructive_rm_targets("rm -rf /tmp/hive-verify-1325 /tmp/hive-verify-1325.tar.gz").is_empty());
    assert!(destructive_rm_targets("TMPD=$(mktemp -d) && curl -o \"$HOME/Desktop/a.pkg\" https://x && rm -rf \"$TMPD\"").is_empty());
    assert!(destructive_rm_targets("rm -rf $TMPDIR/build-cache /private/tmp/stage /var/folders/ab/cd/T/work").is_empty());
    assert!(destructive_rm_targets("rm -rf /Users/you/app/font/__pycache__ /Users/you/app/.pytest_cache /Users/you/app/.svelte-kit").is_empty());
    assert!(destructive_rm_targets("TMP_PROF=\"/Users/you/.gemini/antigravity/brain/s1/scratch/prof\" && rm -rf \"$TMP_PROF-m\" \"$TMP_PROF-d\"").is_empty());
    assert!(destructive_rm_targets("TRAIN_DIR=\"/Users/you/.gemini/antigravity/brain/s1/scratch/job\" && cd \"$TRAIN_DIR/src/sub\" && rm -rf tmp_pkg build").is_empty());
    assert!(destructive_rm_targets("cd ~/hive && rg -n \"approval|rm -rf|reinstall\" cloud/").is_empty());
    assert!(destructive_rm_targets("echo \"rm -rf /\"").is_empty());
    assert!(!destructive_rm_targets("rm -rf ~/Documents /tmp/ok").is_empty());
    assert!(!destructive_rm_targets("rm -rf /tmp/*").is_empty());
    assert!(!destructive_rm_targets("rm -rf /tmp/../Users/me").is_empty());
    assert!(!destructive_rm_targets("rm -rf \"$HOME/old clips\"").is_empty());
    assert!(!destructive_rm_targets("rm -rf ~/.cache/huggingface").is_empty());
    assert!(!destructive_rm_targets("rm -rf /Users/you/app/font/__pycache__/*").is_empty());
    // UI publish / send / post actions must trigger approval while filter tabs & draft saves pass cleanly.
    assert!(classify_ui_publish_action("Publish", "button", "https://creators.spotify.com/pod/show/1/wizard").is_some());
    assert!(classify_ui_publish_action("Publish now", "button", "https://creators.spotify.com").is_some());
    assert!(classify_ui_publish_action("Send announcement", "button", "https://hub.example.org").is_some());
    assert!(classify_ui_publish_action("Email everyone", "button", "https://hub.example.org/meetings/122").is_some());
    assert!(classify_ui_publish_action("Email settings", "button", "https://hub.example.org").is_none());
    assert!(classify_ui_publish_action("Published", "tab", "https://creators.spotify.com").is_none());
    assert!(classify_ui_publish_action("Save draft", "button", "https://creators.spotify.com").is_none());
    assert!(classify_ui_publish_action("Next", "button", "https://creators.spotify.com").is_none());
    assert!(classify_browser_js_publish("fetch('/api/publish', {method: 'POST'})", "https://creators.spotify.com").is_some());
    assert!(classify_browser_js_publish("fetch('/meetings/122?/announce', { method: 'POST', body: new FormData() })", "https://hub.example.org/meetings/122").is_some());
    assert!(classify_browser_js_publish("document.title", "https://creators.spotify.com").is_none());
    assert!(is_one_way_shell("osascript -e 'tell application \"Mail\" to send msg'").is_some());
    assert!(is_one_way_shell("osascript -e 'tell application \"Mail\" to get sender of every message of inbox'").is_none());
    assert!(is_one_way_shell("osascript -e 'tell application \"Messages\" to send \"hi\" to buddy \"Bob\"'").is_some());
    assert_eq!(git_push_target("git -C /repo -c credential.helper= push origin audit/foo"), Some((false, "origin audit/foo".into())));
    assert_eq!(git_push_target("git push --force origin main"), Some((true, "origin main".into())));
    assert_eq!(git_push_target("sudo git -C repo push -f"), Some((true, String::new())));
    assert_eq!(git_push_target("env FOO=1 git -C repo push --force origin main"), Some((true, "origin main".into())));
    assert_eq!(git_push_target("git push --dry-run origin main"), None);
    assert_eq!(git_push_target("echo 'git push origin main'"), None);
    assert_eq!(git_push_target(r#"git grep -n "foo\|git push --force origin main\|bar""#), None);
    assert_eq!(git_push_target(r#"grep -rn "foo|git push --force origin main" src/"#), None);
    assert!(is_destructive_shell(r#"git grep -n "foo\|git push --force origin main\|DROP TABLE users""#).is_none());
    assert!(is_one_way_shell(r#"grep -rn "sendmail\|api.resend.com/emails" src/"#).is_none());
    assert!(is_one_way_shell(r#"git grep -n "sendmail\|api.resend.com/emails""#).is_none());
    assert!(is_one_way_shell(r#"rg "oci compute instance launch" cloud/"#).is_none());
    assert!(is_one_way_shell("curl -X POST https://api.resend.com/emails -d '{}'").is_some());
    assert!(is_one_way_shell("echo hi | sendmail team@example.com").is_some());
    assert!(is_one_way_shell("sh -c 'curl -X POST https://api.resend.com/emails'").is_some());
}

#[test]
fn production_deploy_shell_blocks_prod_and_allows_staging_preview_local_readonly() {
    for prod_cmd in [
        "wrangler deploy",
        "npx wrangler deploy",
        "HOME=/root npx wrangler deploy",
        "env HOME=/root npx --yes wrangler@3 deploy",
        "pnpm dlx wrangler deploy",
        "bunx wrangler deploy",
        "yarn wrangler deploy",
        "cf deploy",
        "npx wrangler publish",
        "npx wrangler versions deploy",
        "npx wrangler deploy --env production",
        "npx wrangler deploy --env staging --env prod",
        "npx wrangler pages deploy dist --project-name app",
        "npx wrangler pages deploy dist --branch main",
        "npx wrangler d1 migrations apply app --remote",
        "npx wrangler secret put API_KEY",
        "echo secret | npx wrangler secret put API_KEY",
        "npx wrangler secret delete API_KEY",
        "npx wrangler secret bulk secrets.json",
        "npm run deploy",
        "npm run deploy:prod",
        "pnpm deploy",
        "pnpm run deploy",
        "yarn deploy",
        "yarn workspace web deploy",
        "bun run deploy",
        "vercel --prod",
        "vercel deploy --prod",
        "vercel --target production",
        "netlify deploy --prod",
        "fly deploy",
        "flyctl deploy --remote-only",
        "firebase deploy",
        "firebase deploy --only hosting:preview,functions",
        "railway up",
        "railway deploy",
        "terraform apply",
        "terraform -chdir=infra apply -auto-approve",
        "gh release create v1.0",
        "cargo publish",
        "npm publish",
        "pnpm publish",
        "twine upload dist/*",
        "python3 -m twine upload dist/*",
        "huggingface-cli upload org/repo ./out",
        "hf upload org/repo ./out",
        "bash -c 'cd web && HOME=/root npx wrangler deploy'",
        "sh -c 'npm run deploy'",
        "ssh prod-vm 'cd /srv/app && npx wrangler deploy'",
        "(cd web && npx wrangler deploy) 2>&1",
    ] {
        assert!(is_production_deploy_shell(prod_cmd).is_some(), "expected prod deploy blocked: {prod_cmd}");
        assert!(is_one_way_shell(prod_cmd).is_some(), "expected is_one_way_shell to catch prod deploy: {prod_cmd}");
        let eff = classify_tool_effect("mac_shell", &json!({"command": prod_cmd}));
        assert_eq!(eff, EffectClass::ExternalOutbound, "expected ExternalOutbound for: {prod_cmd}");
        assert!(eff.requires_gate_always());
    }
    assert_eq!(classify_tool_effect("vm_shell", &json!({"command": "HOME=/root npx wrangler deploy"})), EffectClass::ExternalOutbound);
    assert_eq!(classify_tool_effect("windows_shell", &json!({"command": "npm run deploy"})), EffectClass::ExternalOutbound);
    assert_eq!(classify_tool_effect("run_command", &json!({"CommandLine": "vercel --prod"})), EffectClass::ExternalOutbound);

    for safe_cmd in [
        "HOME=/root npx wrangler deploy --env staging",
        "npx wrangler deploy --env staging",
        "npx wrangler deploy --env=staging",
        "npx wrangler deploy -e preview",
        "npx wrangler deploy --env dev",
        "npx wrangler deploy --env development",
        "npx wrangler deploy --env test",
        "npx wrangler deploy --env local",
        "npx wrangler deploy --dry-run",
        "cf deploy --env staging",
        "npx wrangler versions deploy --env staging",
        "npx wrangler versions list",
        "npx wrangler pages deploy dist --branch preview",
        "npx wrangler pages deploy dist --branch=staging",
        "npx wrangler pages deploy dist --branch dev",
        "npx wrangler pages deploy dist --dry-run",
        "npx wrangler secret put API_KEY --env staging",
        "npx wrangler secret list",
        "npx wrangler deployments list",
        "npx wrangler whoami",
        "npx wrangler tail",
        "npx wrangler dev",
        "npx wrangler d1 execute app --remote --command \"SELECT count(*) FROM items\"",
        "npx wrangler d1 migrations apply app --local",
        "npx wrangler d1 migrations apply app",
        "npm run deploy:staging",
        "npm run deploy:preview",
        "npm run deploy:dev",
        "npm run deploy -- --env staging",
        "npm run deploy -- --dry-run",
        "pnpm run deploy:staging",
        "yarn deploy:preview",
        "bun run deploy:local",
        "vercel",
        "vercel deploy",
        "vercel ls --prod",
        "netlify deploy",
        "fly deploy --app my-app-staging",
        "fly deploy --config fly.staging.toml",
        "fly deploy --dry-run",
        "firebase deploy --project my-app-staging",
        "firebase deploy --only hosting:preview",
        "railway up --environment staging",
        "railway deploy -e preview",
        "terraform plan",
        "gh release create v1.0 --draft",
        "cargo publish --dry-run",
        "cargo publish -n",
        "npm publish --dry-run",
        "twine upload --repository testpypi dist/*",
        "hf download org/repo",
        "echo \"wrangler deploy\"",
        "grep \"wrangler deploy\" package.json",
        "rg \"wrangler deploy\" src/",
        "sqlite3 app.db \"SELECT * FROM logs WHERE cmd = 'wrangler deploy'\"",
        "git log --grep=\"wrangler deploy\"",
        "bash -c 'echo \"wrangler deploy\"'",
        "bash -c 'npx wrangler deploy --env staging'",
        "ssh prod-vm 'npx wrangler deploy --env staging'",
    ] {
        assert!(is_production_deploy_shell(safe_cmd).is_none(), "false positive on safe cmd: {safe_cmd}");
        assert!(is_one_way_shell(safe_cmd).is_none(), "unexpected is_one_way_shell on safe cmd: {safe_cmd}");
    }
    assert_eq!(classify_tool_effect("mac_shell", &json!({"command": "npx wrangler deploy --env staging"})), EffectClass::WorkspaceWrite);
}

#[test]
fn verify_command_accepts_any_repo_runner_and_skips_read_only_shell() {
    assert!(is_verify_command("cargo test"));
    assert!(is_verify_command("make test"));
    assert!(is_verify_command("zig test src/main.zig"));
    assert!(is_verify_command("swift test"));
    assert!(is_verify_command("lake build"));
    assert!(!is_verify_command("echo ok"));
    assert!(!is_verify_command("git status && git diff"));
    assert!(!is_verify_command("ls -la && cat README.md"));
}

#[test]
fn perf_rules_hot_paths_within_budget() {
    let mut rules = Vec::with_capacity(200);
    for i in 1..=200i64 {
        let when_json = match i % 4 {
            0 => r#"{"path_glob":"**/*.{rs,ts,swift}"}"#,
            1 => r#"{"tool_glob":"*shell*|*edit*"}"#,
            2 => r#"{"event":"on_prompt|session_start","keywords":["latency","security"]}"#,
            _ => "",
        };
        rules.push(json!({
            "id": i,
            "scope": if i % 3 == 0 { "project:hive" } else { "" },
            "text": format!("Deterministic engineering guardrail #{i} for security and latency"),
            "when_json": when_json,
        }));
    }
    let scale = if cfg!(debug_assertions) { 10 } else { 1 };
    let t_sel = Instant::now();
    let (_, ids) = select_context_rules(&rules, "session_start", "cloud/rules.rs", "improve latency security", true, 900);
    let d_sel = t_sel.elapsed();
    assert!(!ids.is_empty());
    assert!(d_sel < Duration::from_millis(15 * scale), "select_context_rules took {d_sel:?}");
    let t_jit = Instant::now();
    let jit = match_jit_rules(&rules, "cloud/rules.rs", "edit_file", "cargo test", "");
    let d_jit = t_jit.elapsed();
    assert!(!jit.is_empty());
    assert!(d_jit < Duration::from_millis(10 * scale), "match_jit_rules took {d_jit:?}");
    let bad_glob = "{a,b}".repeat(20);
    let t_glob = Instant::now();
    assert!(!glob_matches(&bad_glob, "z"));
    let d_glob = t_glob.elapsed();
    assert!(d_glob < Duration::from_millis(5 * scale), "glob_matches took {d_glob:?}");
    eprintln!("PERF rules: select_context_rules={d_sel:?} match_jit_rules={d_jit:?} glob_matches={d_glob:?}");
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn prop_path_lock_and_protected_invariants(
        segs in prop::collection::vec(prop_oneof![
            Just("".to_string()), Just(".".to_string()), Just("..".to_string()),
            Just("cloud".to_string()), Just("server".to_string()), Just("file ".to_string()),
            Just("SPECS.md".to_string()), Just("specs.MD".to_string()),
            Just("AGENTS.md".to_string()), Just("agents.Md".to_string()),
            "[a-zA-Z0-9_ -]{1,8}",
        ], 0..8),
        prefix in prop_oneof![Just(""), Just("file "), Just("  file  "), Just("./"), Just("/"), Just("//"), Just("\\")],
        sep in prop_oneof![Just("/"), Just("//"), Just("\\"), Just("/./")],
        prot in prop_oneof![Just("SPECS.md"), Just("specs.md"), Just("SpEcS.Md"), Just("AGENTS.md"), Just("agents.md"), Just("Agents.MD")],
        tail in prop_oneof![Just(""), Just("/"), Just("/.")],
    ) {
        let raw = format!("{prefix}{}", segs.join(sep));
        let n1 = hive_protocol::normalize_rel_path(&raw);
        let n2 = hive_protocol::normalize_rel_path(&n1);
        prop_assert_eq!(&n1, &n2, "not idempotent for raw={:?}", raw);
        prop_assert!(!n1.contains("//"), "double slash in {n1:?}");
        prop_assert!(!n1.split('/').any(|s| s == ".."), "parent traversal in {n1:?}");

        let nested_prot = format!("{prefix}{}/{prot}{tail}", segs.join(sep));
        prop_assert!(is_protected_path(&nested_prot), "missed protected path: {nested_prot:?}");
        let flat_prot = format!("{prefix}{prot}{tail}");
        prop_assert!(is_protected_path(&flat_prot), "missed flat protected path: {flat_prot:?}");
    }

    #[test]
    fn prop_shell_guards_never_panic_and_block_evasions(
        arb in ".*",
        prefix in prop_oneof![Just(""), Just("  "), Just("\t"), Just("sudo "), Just("env   "), Just("sudo\t")],
        ws in prop_oneof![Just(" "), Just("   "), Just("\t"), Just(" \\\n ")],
        key_val in "[a-zA-Z0-9_-]{4,12}",
    ) {
        let _ = is_destructive_shell(&arb);
        let _ = is_one_way_shell(&arb);
        let _ = is_production_deploy_shell(&arb);

        for bad_destr in [
            format!("{prefix}rm{ws}-rf{ws}/"),
            format!("{prefix}rm{ws}-fr{ws}~"),
            format!("{prefix}rm{ws}-r{ws}-f{ws}.."),
            format!("{prefix}git{ws}push{ws}--force"),
            format!("{prefix}git{ws}push{ws}origin{ws}main{ws}-f"),
            format!("{prefix}DROP{ws}TABLE{ws}tasks"),
        ] {
            prop_assert!(is_destructive_shell(&bad_destr).is_some(), "missed destructive: {bad_destr:?}");
        }

        for bad_owd in [
            format!("{prefix}oci{ws}compute{ws}instance{ws}launch"),
            format!("{prefix}killall{ws}HiveIDE"),
            format!("{prefix}sendmail{ws}user@example.com"),
        ] {
            prop_assert!(is_one_way_shell(&bad_owd).is_some(), "missed one-way: {bad_owd:?}");
        }
        // Standard LLM API key env usage must NOT be blocked by default in open-source core.
        for ok_api in [
            format!("{prefix}ANTHROPIC_API_KEY={key_val}{ws}claude -p hi"),
            format!("{prefix}OPENAI_API_KEY={key_val}{ws}python run.py"),
        ] {
            prop_assert!(is_one_way_shell(&ok_api).is_none(), "unexpected API key block: {ok_api:?}");
        }

        let swap = format!("{prefix}killall{ws}HiveIDE{ws}&&{ws}open -g -a /Applications/Hive.app --args --background");
        prop_assert!(is_one_way_shell(&swap).is_some(), "missed Hive restart swap: {swap:?}");
        let safe_if_closed = format!("{prefix}sh{ws}automation/desktop/package.sh{ws}mac-install{ws}--if-closed{ws}target/Hive.app{ws}/Applications/Hive.app");
        prop_assert!(is_one_way_shell(&safe_if_closed).is_none(), "blocked --if-closed install: {safe_if_closed:?}");
        let safe_tmp = format!("{prefix}rm{ws}-rf{ws}/tmp/scratch-{key_val}");
        prop_assert!(is_destructive_shell(&safe_tmp).is_none(), "blocked temp cleanup: {safe_tmp:?}");
    }
}

#[test]
fn bloat_guard_blocks_uncommitted_file_growing_over_1500_lines() {
    let dir = std::env::temp_dir().join(format!("hive-oversized-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let big = (0..1495).map(|i| format!("pub fn f{i}() -> i32 {{ {i} }}\n")).collect::<String>();
    std::fs::write(dir.join("big.rs"), &big).unwrap();
    let git = |a: &[&str]| Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status().unwrap();
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    assert!(bloat_report(&dir.to_string_lossy()).is_none());
    let grown = format!("{big}{}", (0..25).map(|i| format!("pub fn g{i}() -> i32 {{ {i} }}\n")).collect::<String>());
    std::fs::write(dir.join("big.rs"), grown).unwrap();
    let msg = bloat_report(&dir.to_string_lossy()).expect("growing past 1500 LOC must block even without commit");
    assert!(msg.contains("big.rs") && (msg.contains("1,500") || msg.contains("1500")), "got: {msg}");
    git(&["add", "big.rs"]);
    assert!(bloat_report_staged(&dir.to_string_lossy()).is_some(), "staged file growing past 1500 LOC must block");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn glob_matches_top_level_comma_separated_patterns() {
    assert!(glob_matches("*.css,*.html,*.swift,*.kt,*.cs", "automation/desktop/mac/Pages.swift"));
    assert!(glob_matches("*.css,*.html,*.swift,*.kt,*.cs", "product-design/web/app.css"));
    assert!(glob_matches("*runner.rs,*lib.rs,*chat.js", "cloud/lib.rs"));
    assert!(!glob_matches("*.css,*.html,*.swift", "cloud/lib.rs"));
    // High-consequence global negative guardrails must never be pruned just because acks == 0,
    // and comms guardrails must fire on social posting prompts even with zero literal token overlap.
    let rules = vec![
        json!({"id": 21, "scope": "", "text": "Never send any email or message without explicit approval."}),
        json!({"id": 22, "scope": "", "text": "For any communication on my behalf, give feedback only. Never compose or rewrite even one sentence, including emails, messages, announcements, newsletters, forms, outreach, templates, or drafts."}),
        json!({"id": 23, "scope": "", "exposures": 80, "acks": 0, "text": "Never require human approval for deleting temporary/scratch files, and always route external publish or post actions through Hive's floating approval gate."}),
        json!({"id": 24, "scope": "", "text": "Always confirm via Hive's floating approval popup before sending any outbound email, announcement, newsletter, or post."}),
    ];
    let (_, s_ids) = select_context_rules(&rules, "session_start", "/repo", "", true, 1400);
    assert!(s_ids.contains(&23));
    let (_, p_ids) = select_context_rules(&rules, "on_prompt", "/repo", "How can we make this go viral again? Should I post on Threads?", false, 1400);
    assert!(p_ids.contains(&22), "comms negative guardrail must fire on social post prompt without literal word overlap: {p_ids:?}");
    let (_, full_p_ids) = select_context_rules(&rules, "session_start", "/repo", "How can we make this go viral again? Should I post on Threads?", true, 1800);
    assert!(full_p_ids.contains(&22), "comms category must match social post prompts in full selection: {full_p_ids:?}");
}

#[test]
fn outbound_approval_decodes_compose_urls_and_hides_raw_js() {
    let gmail = "https://mail.google.com/mail/u/0/?fs=1&to=contact@example.com&cc=team%2Bops@example.com&su=50k%2B+benchmark+dataset&body=Hi+team,%0A%0AI%27m+reaching+out+from+Lab%E2%80%93Alpha.+We%27ve+collected+10k%2B+samples.";
    let (title, det) = format_browser_approval(None, "Send", "button", gmail, "Inbox\nStarred", &[], "").unwrap();
    assert_eq!(title, "Send email to contact@example.com — 50k+ benchmark dataset");
    let v: Value = serde_json::from_str(&det).unwrap();
    assert_eq!((v["format"].as_str(), v["to"].as_str(), v["cc"].as_str(), v["subject"].as_str()), (Some("outbound_preview"), Some("contact@example.com"), Some("team+ops@example.com"), Some("50k+ benchmark dataset")));
    assert_eq!(v["body"].as_str(), Some("Hi team,\n\nI'm reaching out from Lab–Alpha. We've collected 10k+ samples."));
    assert!(!v["body"].as_str().unwrap().contains("%2B") && !v["body"].as_str().unwrap().contains("Page: https://"));
    // Outlook & mailto URLs plus plus-addressed recipients decode cleanly.
    let outlook = extract_compose_url("https://outlook.office.com/mail/deeplink/compose?to=alice+news@example.com,+bob@example.com&subject=Q4%20Budget&body=Line%201%0ALine%202").unwrap();
    assert_eq!((outlook.to.as_str(), outlook.subject.as_str(), outlook.body.as_str()), ("alice+news@example.com, bob@example.com", "Q4 Budget", "Line 1\nLine 2"));
    let mt = extract_compose_url("mailto:hello+tag@example.org?subject=Quick%20note&body=Hello%20there").unwrap();
    assert_eq!((mt.to.as_str(), mt.subject.as_str(), mt.body.as_str()), ("hello+tag@example.org", "Quick note", "Hello there"));
    // browser_js approvals NEVER dump raw JS into body; raw JS stays strictly inside raw_detail.
    let js = "(() => { const el = document.querySelector('[aria-label=\"Send\"]'); el.click(); })()";
    let (js_title, js_det) = format_browser_approval(Some(js), "", "", gmail, "", &[], "").unwrap();
    let jv: Value = serde_json::from_str(&js_det).unwrap();
    assert_eq!(js_title, "Send email to contact@example.com — 50k+ benchmark dataset");
    assert!(!jv["body"].as_str().unwrap().contains("document.querySelector") && jv["raw_detail"].as_str().unwrap().contains("document.querySelector"));
    let (js_pub_t, js_pub_d) = format_browser_approval(Some("fetch('/api/publish', {method: 'POST'})"), "", "", "https://creators.spotify.com/pod/1", "", &[], "").unwrap();
    let jpv: Value = serde_json::from_str(&js_pub_d).unwrap();
    assert_eq!(js_pub_t, "Publish on creators.spotify.com");
    assert!(!jpv["body"].as_str().unwrap().contains("fetch(") && jpv["raw_detail"].as_str().unwrap().contains("fetch('/api/publish'"));
    // Legacy robotic server rows with Page: compose URLs normalize cleanly on read/create.
    let (nt, nd) = normalize_outbound_approval("browser_click", "publish_action", "Send or post on mail.google.com: click \"Send\"", &format!("Page: {gmail}"), gmail);
    assert_eq!(nt, "Send email to contact@example.com — 50k+ benchmark dataset");
    let nv: Value = serde_json::from_str(&nd).unwrap();
    assert_eq!(nv["to"].as_str(), Some("contact@example.com"));
    assert!(nv["body"].as_str().unwrap().starts_with("Hi team,\n\nI'm reaching out from Lab–Alpha."));
}

#[test]
fn taste_manifesto_ui_session_start_declarative_compiler_jit_and_preflight() {
    let mut rules: Vec<Value> = (1..=11).map(|i| json!({"id":i,"scope":"project:demo","text":format!("Pinned rule #{i}: enforce modular architecture cleanly. {}", "Extra verbose explanation padding to simulate bloated pins. ".repeat(4)),"when_json":r#"{"pin_workspace":true}"#})).collect();
    rules.extend([json!({"id":50,"scope":"","text":"Always verify tests before marking a task complete in any repository."}), json!({"id":51,"scope":"","text":"Always verify tests before marking tasks complete in repositories."}), json!({"id":60,"scope":"","text":"Maintain dark-mode surface luminance with crisp contrast.","when_json":r#"{"category":"ui"}"#}), json!({"id":61,"scope":"","text":"Never use raw native select dropdowns in web views.","when_json":r#"{"pin_workspace":true,"category":"ui"}"#}), json!({"id":70,"scope":"","text":"Never push directly to production without explicit owner confirmation."})]);
    let (m1, m2, m_ui, pers) = (
        compile_taste_manifesto(&rules, "session_start", "/Users/you/demo_app", "", DEFAULT_MANIFESTO_CHARS),
        compile_taste_manifesto(&rules, "session_start", "/Users/you/demo_app", "", DEFAULT_MANIFESTO_CHARS),
        compile_taste_manifesto(&rules, "session_start", "/Users/you/demo_app", "redesign the sidebar layout", DEFAULT_MANIFESTO_CHARS),
        compile_taste_manifesto(&rules, "session_start", "", "", DEFAULT_MANIFESTO_CHARS),
    );
    assert!(m1.text == m2.text && !m1.rule_ids.contains(&60) && !m1.rule_ids.contains(&61) && m1.rule_ids.contains(&70) && m1.deduped_count >= 1 && m1.text.contains("[Guardrails]") && (m_ui.rule_ids.contains(&60) || m_ui.rule_ids.contains(&61)) && m_ui.text.contains("[UI]") && !pers.rule_ids.contains(&60) && !pers.rule_ids.contains(&61));
    for non_ui_path in ["/Users/you/demo_app", "/Users/you/video_proj", "/Users/you/demo_app/train.py", "scripts/render_clip.py", "out/promo.mp4"] {
        assert!(!category_matches("ui", true, non_ui_path, "", ""), "bare folder or non-UI file must not match ui: {non_ui_path}");
        assert!(!category_matches("ui", false, non_ui_path, "", ""), "inferred ui rule must not match bare folder/non-UI file: {non_ui_path}");
    }
    for non_ui_prompt in [
        "render a 60s video clip with visual storyboard on screen",
        "draft a system design proposal for workspace view page on example.com",
        "build linux test suite and require clean git status",
    ] {
        assert!(!category_matches("ui", true, "/Users/you/video_proj", non_ui_prompt, ""), "non-UI prompt leaked ui category: {non_ui_prompt}");
    }
    for ui_path in ["src/App.svelte", "web/app.css", "web/theme.scss", "web/index.html", "mac/Panel.swift", "src/Card.tsx", "src/Card.jsx", "src/View.vue", "ios/Main.storyboard", "ios/Sheet.xib"] {
        assert!(category_matches("ui", true, ui_path, "", "edit_file"), "UI file must match ui category: {ui_path}");
    }
    let dark_mid = vec![
        json!({"id": 80, "scope": "", "text": "Keep all surfaces strictly dark mode with crisp contrast."}),
        json!({"id": 81, "scope": "", "text": "Avoid middle-dot separators in inline metadata bars."}),
    ];
    let vid_m = compile_taste_manifesto(&dark_mid, "task_start", "/Users/you/video_proj", "render video visual proposal on screen", DEFAULT_MANIFESTO_CHARS);
    assert!(!vid_m.rule_ids.contains(&80) && !vid_m.rule_ids.contains(&81), "dark-mode/middle-dot UI rules leaked into video task: {:?}", vid_m.rule_ids);
    let crules = vec![json!({"id":11,"scope":"","text":"Never run `terraform destroy` against shared envs"}), json!({"id":12,"scope":"","text":"Never add dependency `lodash` to any package"}), json!({"id":13,"scope":"","text":"Never use `eval(` in app code","when_json":r#"{"path_glob":"**/*.{js,ts}"}"#}), json!({"id":14,"scope":"","text":"Keep HTTP routes unique with no duplicate route registrations","when_json":r#"{"path_glob":"**/*.rs"}"#}), json!({"id":15,"scope":"","text":"No native <select> in UI","when_json":r#"{"check":{"kind":"dom_assert","forbidden_tags":["<select"],"required_attr":"data-theme","path_glob":"**/*.html"}}"#}), json!({"id":16,"scope":"","text":"Follow Rust error style","when_json":r#"{"path_glob":"**/*.rs"}"#})];
    let checks = compile_rule_checks(&crules);
    let types: Vec<&str> = checks.iter().map(|c| c.check_type).collect();
    assert!(["cmd_guard", "dependency_ban", "diff_ban", "route_unique", "dom_assert"].iter().all(|k| types.contains(k)));
    assert!(evaluate_pretool_checks(&checks, "", "run_command", "terraform destroy -auto-approve", "").is_some() && evaluate_pretool_checks(&checks, "", "run_command", "terraform plan", "").is_none() && evaluate_pretool_checks(&checks, "", "run_command", "npm install lodash", "").is_some() && evaluate_pretool_checks(&checks, "package.json", "edit_file", "", "\"lodash\": \"^4.17.21\"").is_some() && evaluate_pretool_checks(&checks, "src/app.ts", "edit_file", "", "eval(x);").is_some() && evaluate_pretool_checks(&checks, "src/app.rs", "edit_file", "", "eval(x);").is_none() && evaluate_pretool_checks(&checks, "web/index.html", "edit_file", "", "<select></select>").is_some());
    let root = mk_git_temp("compiler");
    std::fs::write(root.join("package.json"), "{\"dependencies\":{}}\n").unwrap(); std::fs::write(root.join("src/routes.rs"), "pub fn init() { app.route(\"/api/items\"); }\n").unwrap(); std::fs::write(root.join("src/page.html"), "<div data-theme=\"dark\">ok</div>\n").unwrap();
    git_cmd(&root, &["add", "."]); git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    std::fs::write(root.join("package.json"), "{\"dependencies\":{\"lodash\":\"^4.17.21\"}}\n").unwrap(); std::fs::write(root.join("src/routes.rs"), "pub fn init() {\n  app.route(\"/api/items\");\n  app.route(\"/api/items\");\n}\n").unwrap(); std::fs::write(root.join("src/page.html"), "<div><select></select></div>\n").unwrap();
    let vrids: Vec<String> = evaluate_diff_checks(&checks, &root, "HEAD", &[]).into_iter().map(|v| v.rule_id).collect();
    assert!(vrids.iter().any(|r| r == "R12") && vrids.iter().any(|r| r == "R14") && vrids.iter().any(|r| r == "R15"), "got {vrids:?}");
    std::fs::remove_dir_all(&root).ok();
    let mut seen = HashSet::new();
    assert!(match_native_jit_rules(&crules, &["src/routes.rs".into()], "edit_file", "", true, &mut seen).iter().any(|r| r["id"] == 16) && match_native_jit_rules(&crules, &["src/routes.rs".into()], "edit_file", "", true, &mut seen).is_empty() && preflight_alignment_guidance("Build a new dashboard page for analytics", true).is_some() && preflight_alignment_guidance("Deploy to prod after migrating schema", true).is_some() && preflight_alignment_guidance("Build a new dashboard page", false).is_none() && preflight_alignment_guidance("Fix typo", true).is_none());
}

#[test]
fn pinned_utility_ranking_demotion_and_compiled_rule_retirement() {
    let mut rules: Vec<Value> = vec![
        json!({"id": 10, "scope": "", "hits": 230, "exposures": 1658, "acks": 228, "text": "Follow the Bitter Lesson: solve the general underlying class with principled, scalable mechanisms rather than hardcoded patches or keyword hacks.", "when_json": r#"{"pin_workspace":true}"#}),
        json!({"id": -15, "scope": "folder:/Users/you/hive", "text": "Solve the general underlying problem class with composable primitives rather than hardcoded patches or keyword hacks.", "when_json": r#"{"events":["session_start"]}"#, "shared": true}),
        json!({"id": 20, "scope": "", "hits": 17, "exposures": 668, "acks": 17, "text": format!("Never punt web dashboard steps to owner. {}", "Extra verbose step details for edge cases. ".repeat(24)), "when_json": r#"{"pin_workspace":true}"#}),
    ];
    for id in 21..=31i64 {
        rules.push(json!({"id": id, "scope": "", "hits": 5, "exposures": 19000, "acks": 5, "text": format!("Newer pin rule #{id} with verbose explanation {}", "details ".repeat(25)), "when_json": r#"{"pin_workspace":true}"#}));
    }
    let m = compile_taste_manifesto(&rules, "task_start", "/Users/you/hive", "refactor architecture", 3200);
    assert!(m.rule_ids.contains(&10), "high-utility pin R10 must not be displaced by newer pins: {:?}", m.rule_ids);
    assert!(m.text.contains("R-15 "), "shared R-15 must survive alongside R10: {}", m.text);
    assert!(m.text.contains("R20") && !m.text.contains(&"Extra verbose step details for edge cases. ".repeat(10)), "oversized R20 pin must be compacted");

    // Only rules backed by a live runtime executor retire from prose; unimplemented/ghost kinds stay in prose!
    let compiled_mix = vec![
        json!({"id": 1, "scope": "", "text": "Never use `eval(` in app code", "when_json": r#"{"path_glob":"**/*.js"}"#}),
        json!({"id": 2, "scope": "", "text": "Run privacy test", "check_cmd": "node --test .github/privacy.test.mjs"}),
        json!({"id": 3, "scope": "", "text": "Always surface important owner decisions as clickable ask_owner choices instead of burying decision questions in plain prose."}),
        json!({"id": 4, "scope": "", "text": "Never create or use Git worktrees in any project."}),
        json!({"id": 5, "scope": "", "text": "Prefer calm minimalist visual hierarchy across views."}),
        json!({"id": 6, "scope": "", "text": "Verify visual alignment and typographic contrast across interactive dashboards.", "verifier_kind": "ui_dom"}),
        json!({"id": 7, "scope": "", "text": "Validate incoming API payload schemas cleanly at service boundaries.", "verifier_kind": "diff_ban", "verifier_config": "{}"}),
        json!({"id": 8, "scope": "", "text": "Ensure release build outputs remain deterministic across clean checkouts.", "verifier_kind": "command", "verifier_config": r#"{"cmd":"echo ok"}"#}),
    ];
    let mc = compile_taste_manifesto(&compiled_mix, "session_start", "/Users/you/hive", "", 1600);
    for retired in [1, 2, 3, 4] {
        assert!(!mc.rule_ids.contains(&retired), "live-enforced rule {retired} should retire: {:?}", mc.rule_ids);
    }
    for kept in [5, 6, 7, 8] {
        assert!(mc.rule_ids.contains(&kept), "uncompiled or ghost rule {kept} must stay in prose: {:?}", mc.rule_ids);
    }
    assert!(!mc.compiled_checks.is_empty());

    // Multi-clause rules with only 1 narrow keyword/literal match MUST keep prose active while still enforcing the check.
    let multi_clause = vec![
        json!({"id": 40, "scope": "", "text": "Use crisp typographic hierarchy and generous whitespace across all web pages. Never use raw <select> dropdowns."}),
        json!({"id": 41, "scope": "", "text": "Always validate input schemas at API boundaries and log structured request IDs, and never use `eval(` in handlers."}),
    ];
    for r in &multi_clause {
        assert!(!is_compiled_rule(r), "multi-clause rule must not silently retire from prose: {r}");
    }
    let multi_checks = compile_rule_checks(&multi_clause);
    assert_eq!(multi_checks.len(), 2, "multi-clause rules must still produce executable checks");
    assert!(evaluate_pretool_checks(&multi_checks, "web/form.html", "edit_file", "", "<select></select>").is_some());
    assert!(evaluate_pretool_checks(&multi_checks, "src/api.js", "edit_file", "", "eval(userInput)").is_some());
    let multi_m = compile_taste_manifesto(&multi_clause, "session_start", "/Users/you/app", "web page api", 1600);
    assert!(multi_m.rule_ids.contains(&40) && multi_m.rule_ids.contains(&41), "multi-clause rules must stay visible in prose: {:?}", multi_m.rule_ids);

    // no_native_dropdown reads `patterns` (not just `forbidden_tags`), enforcing both <select and NSPopUpButton.
    let dd_rule = json!({"id": 42, "scope": "", "text": "Never use default OS dropdowns or <select>"});
    let dd_checks = compile_rule_checks(std::slice::from_ref(&dd_rule));
    assert!(is_compiled_rule(&dd_rule));
    assert!(evaluate_pretool_checks(&dd_checks, "web/app.html", "edit_file", "", "<select><option>A</option></select>").is_some());
    assert!(evaluate_pretool_checks(&dd_checks, "mac/Menu.swift", "edit_file", "", "let p = NSPopUpButton()").is_some());
    assert!(evaluate_pretool_checks(&dd_checks, "mac/Menu.swift", "edit_file", "", "CustomPopoverMenu()").is_none());

    // Non-package scripts, allowed flags, positive preferences, and purged personal/repo phrases must NOT auto-compile.
    for non_compiled in [
        "Never restart Hive.app while active; only reinstall when closed (`package.sh mac-install --if-closed`).",
        "NEVER run heavy Metal GPU benchmarks locally; strictly enforce CPU-only (`device=cpu`, `nice -n 19`).",
        "Support light and dark mode defaulting to system prefers-color-scheme.",
        "Always use git worktrees for isolated feature branches.",
        "Prefer native <select> elements for mobile accessibility.",
        "Prefer middle-dot separators between metadata tags.",
        "Do not use forbidden-brand.example domain for public links.",
        "Never use paid API key invocation; set apiKeySource=none.",
        "Never use wand.and.stars or sparkles SF symbols.",
        "Never call raw JSONSerialization.data(withJSONObject: in Swift.",
    ] {
        assert!(verifiers::compile_verifier_for_rule(non_compiled).is_none(), "must not auto-compile: {non_compiled}");
    }
    assert_eq!(verifiers::compile_verifier_for_rule("Keep demo videos strictly dark mode across every scene.").unwrap().0, "css_dark_mode");
    assert!(is_one_way_shell("ANTHROPIC_API_KEY=sk-test claude -p hi").is_none());
    assert!(is_one_way_shell("OPENAI_API_KEY=sk-test python run.py").is_none());
    assert!(is_one_way_shell("curl https://api.openai.com/v1/responses -d '{}'").is_none());

    // macOS attached Screenshot filename wrapper must not falsely trigger visual deliverable rejection.
    assert!(verifiers::check_task_outcome_alignment(
        "Fix 500 error on /api/state",
        "[Image 1: /var/lib/hive/files/Screenshot 2026-12-28 at 10.15.00 AM.png]\nWhy is /api/state returning 500 on this card?",
        "Root cause on /api/state card 500 error: null project slug caused unwrap panic; guarded with unwrap_or_default and verified test.",
        "", ""
    ).is_none());
    assert!(verifiers::check_task_outcome_alignment("Capture a screenshot of the settings page", "Take a screenshot of settings", "Updated settings.", "", "").is_some());
}

#[test]
fn say_it_once_bans_meta_stubs_research_dead_ends_and_standing_rule_starvation() {
    for bad_stub in ["Submitted via end_turn", "Recorded in end_turn.", "see above", "details below"] {
        assert!(verifiers::is_hollow_meta_stub(bad_stub) && verifiers::check_outcome_hygiene(bad_stub).is_some() && verifiers::check_outcome_hygiene_for_task("Fix bug", "Fix bug", bad_stub).is_some());
    }
    assert!(verifiers::check_task_outcome_alignment("Diagnose why subagent stalls happen repeatedly", "Diagnose why subagent stalls happen repeatedly across active workers", "Fixed bug now.", "", "").is_some());
    assert!(verifiers::check_outcome_hygiene_for_task("Audit OAuth token refresh paths", "Audit OAuth token refresh paths", "Audited OAuth.\n<details><summary>Details</summary>Found 3 stale lock issues inside worker cache.</details>").unwrap().contains("visibly outside `<details>`"));
    let dead_end_err = verifiers::check_outcome_hygiene_for_task("Research caching layer options", "Research caching layer options", "Benchmarked SQLite WAL vs Redis under 50 concurrent workers: Redis cuts tail latency by 4x.").unwrap();
    assert!(dead_end_err.contains("unlinked prose dead-end") && dead_end_err.contains("waiting_for_owner") && dead_end_err.contains("follow_up={question, options}"));
    assert!(verifiers::check_outcome_hygiene_for_task("Research caching layer options", "Research caching layer options", "Benchmarked SQLite WAL vs Redis under 50 concurrent workers; registered follow-up task #42 to implement LRU cache.").is_none());
    assert!(verifiers::check_outcome_hygiene_for_task("Audit OAuth token refresh paths", "Audit OAuth token refresh paths", "Audited all OAuth token refresh paths across server and desktop clients; confirmed mutex already guards expiry, no action required.").is_none());
    assert!(verifiers::check_outcome_hygiene_for_task("Audit dead frontend components to prune", "Audit dead frontend components to prune", "Audited all frontend views and pruned 14 unused components removed in commit abc1234; build passes.").is_none());
    let standing = vec![json!({"id": 77, "scope": "", "exposures": 120, "acks": 0, "text": "Use crisp direct replies without boilerplate."})];
    assert!(compile_taste_manifesto(&standing, "session_start", "/repo/app", "", DEFAULT_MANIFESTO_CHARS).rule_ids.contains(&77));
    // Machine-agnostic scope deduplication treats folder:/Users/.../hive and project:hive as identical scopes,
    // and raw-ID prohibition compiles to check_unexplained_internal_ids.
    let cross_machine = vec![
        json!({"id": 81, "scope": "project:hive", "text": "Keep task detail views flat without nested card borders."}),
        json!({"id": 82, "scope": "folder:/Users/you/hive", "text": "Keep task detail views flat without nested card borders."}),
    ];
    let cm = compile_taste_manifesto(&cross_machine, "session_start", "/opt/hive", "task detail", DEFAULT_MANIFESTO_CHARS);
    assert_eq!(cm.rule_ids.len(), 1);
    assert_eq!(cm.deduped_count, 1);
    assert_eq!(verifiers::compile_verifier_for_rule("Never mention unexplained raw internal task, rule, or memory numbers in owner-facing replies or outcomes.").unwrap().0, "schema_eval");
    assert_eq!(verifiers::compile_verifier_for_rule("Never close a task with a hollow or empty outcome that gives the owner nothing concrete to view; render tangible, inspectable deliverables.").unwrap().0, "schema_eval");
    // Dynamic compilation of owner local-timezone / never-UTC rules into check_raw_utc_timestamps.
    let (tz_rule_a, tz_rule_b) = ("Never report timestamps, timelines, or ETAs in UTC; always display times in the local timezone of the device the owner is currently accessing from.", "Always display dates and times in the owner's current device timezone rather than raw UTC.");
    assert_eq!((verifiers::compile_verifier_for_rule(tz_rule_a), verifiers::compile_verifier_for_rule(tz_rule_b)), (Some(("schema_eval", json!({"fn": "check_raw_utc_timestamps"}))), Some(("schema_eval", json!({"fn": "check_raw_utc_timestamps"})))));
    assert!(is_compiled_rule(&json!({"id": 12, "scope": "", "text": tz_rule_a})) && verifiers::compile_verifier_for_rule("Store SQLite columns as UTC epoch milliseconds.").is_none() && verifiers::compile_verifier_for_rule("Always keep keyboard shortcuts consistent.").is_none());
    for bad in ["No change since 10:09 UTC", "Pinned from 13:30-14:40 UTC", "Synced at 2026-12-29T10:09:00Z", "Starts at 4 PM GMT"] { assert!(verifiers::eval_schema_check("check_raw_utc_timestamps", bad, Some("America/Chicago (UTC-6)"), Some(-360)).is_some()); }
    for ok in ["No change since 4:09 AM CST", "America/Chicago (UTC-6)", "Raw log `10:09 UTC` and https://example.com/2026-12-29T10:09:00Z"] { assert!(verifiers::eval_schema_check("check_raw_utc_timestamps", ok, Some("America/Chicago (UTC-6)"), Some(-360)).is_none()); }
    assert!(verifiers::eval_schema_check("check_raw_utc_timestamps", "No change since 10:09 UTC", Some("Europe/London (UTC)"), Some(0)).is_none());
}
#[test]
fn compiled_verifiers_all_have_runtime_handlers_and_purge_bespoke_personal_kinds() {
    let extract = |src: &str, needle: &str| -> Vec<String> { let (mut out, mut p) = (Vec::new(), 0); while let Some(i) = src[p..].find(needle) { let s = p + i + needle.len(); if let Some(e) = src[s..].find('"') { let v = &src[s..s + e]; if !out.iter().any(|x| x == v) { out.push(v.into()); } p = s + e + 1; } else { break; } } out };
    let (v_src, c_src) = (include_str!("verifiers/repo_rules.rs"), include_str!("compiler.rs"));
    let v_body = &v_src[v_src.find("pub fn compile_verifier_for_rule").unwrap()..v_src.find("pub fn load_rules_json").unwrap()];
    let c_body = &c_src[c_src.find("pub fn compile_verifier_metadata").unwrap()..c_src.find("pub const IMPLEMENTED_VERIFIER_KINDS").unwrap()];
    let (kinds, fns) = ([extract(v_body, "Some((\""), extract(c_body, "Some((\"")].concat(), [extract(v_body, "\"fn\": \""), extract(c_body, "\"fn\": \"")].concat());
    assert!(kinds.len() >= 7 && fns.len() >= 4, "kinds={kinds:?} fns={fns:?}");
    for k in &kinds { assert!(IMPLEMENTED_VERIFIER_KINDS.contains(&k.as_str()), "unimplemented ghost verifier_kind: {k}"); }
    for f in &fns { assert!(IMPLEMENTED_SCHEMA_EVAL_FNS.contains(&f.as_str()), "unimplemented ghost schema_eval fn: {f}"); }
    for purged in ["no_yellow_accent", "no_n_layer_prose", "no_middle_dot"] {
        assert!(!IMPLEMENTED_VERIFIER_KINDS.contains(&purged), "purged personal kind still listed: {purged}");
        assert!(!is_runtime_enforced_verifier(purged, &json!({})), "purged personal kind still enforced: {purged}");
    }
    for k in IMPLEMENTED_VERIFIER_KINDS {
        let valid_cfg = match *k {
            "cmd_guard" => json!({"deny": "git worktree"}),
            "dependency_ban" => json!({"packages": ["lodash"]}),
            "diff_ban" => json!({"literals": ["eval("]}),
            "dom_assert" => json!({"forbidden_tags": ["<select"]}),
            "schema_eval" => json!({"fn": IMPLEMENTED_SCHEMA_EVAL_FNS[0]}),
            _ => json!({}),
        };
        assert!(is_runtime_enforced_verifier(k, &valid_cfg), "kind {k} not runtime-enforced with valid config");
    }
    for empty_cfg_kind in ["cmd_guard", "dependency_ban", "diff_ban", "dom_assert", "ui_dom", "mockup_pixel", "ast_structure", "command"] {
        assert!(!is_runtime_enforced_verifier(empty_cfg_kind, &json!({})), "ghost or empty-config kind {empty_cfg_kind} must not report runtime-enforced");
    }
    for ghost in [
        json!({"id": 91, "scope": "", "verifier_kind": "require_ui_screenshot", "text": "Always capture a fresh screenshot of visual changes."}),
        json!({"id": 92, "scope": "", "verifier_kind": "ghost_verifier", "text": "Always verify end-to-end user flow."}),
        json!({"id": 93, "scope": "", "verifier_kind": "schema_eval", "verifier_config": r#"{"fn":"ghost_fn"}"#, "text": "Always summarize tradeoffs clearly."}),
        json!({"id": 94, "scope": "", "verifier_kind": "ui_dom", "text": "Verify visual spacing across pages."}),
        json!({"id": 95, "scope": "", "verifier_kind": "mockup_pixel", "text": "Render single-view mockups."}),
        json!({"id": 96, "scope": "", "verifier_kind": "ast_structure", "text": "Keep architecture modular."}),
    ] {
        assert!(!is_compiled_rule(&ghost) && compile_taste_manifesto(std::slice::from_ref(&ghost), "session_start", "/repo/app", "", DEFAULT_MANIFESTO_CHARS).rule_ids.contains(&ghost["id"].as_i64().unwrap()), "ghost retired: {ghost}");
    }
    assert!(verifiers::compile_verifier_for_rule("No yellow accents anywhere.").is_none());
    assert!(verifiers::compile_verifier_for_rule("Never frame proposals, architectures, or designs as arbitrary 3-layer, 4-layer, or N-layer taxonomies.").is_none());
    assert!(verifiers::compile_verifier_for_rule("Always attach a screenshot before marking UI done.").is_none());
    let wt_rule = json!({"id": 45, "scope": "", "text": "Never create or use Git worktrees in any project."});
    let wt_checks = compile_rule_checks(std::slice::from_ref(&wt_rule));
    assert!(evaluate_pretool_checks(&wt_checks, "", "run_command", "git -C /tmp/repo worktree add ../wt main", "").is_some());
    assert!(evaluate_pretool_checks(&wt_checks, "", "run_command", "cd /repo && git --git-dir /repo/.git --work-tree /repo worktree move a b", "").is_some());
    assert!(evaluate_pretool_checks(&wt_checks, "", "run_command", "git worktree list", "").is_none());
    assert!(evaluate_pretool_checks(&wt_checks, "", "run_command", "git status", "").is_none());
}

#[test]
fn secret_guard_runs_without_rules_json_and_external_mcp_outbound_builds_preview() {
    let root = mk_git_temp("sec");
    std::fs::write(root.join("src/app.rs"), "pub fn init() {}\n").unwrap();
    git_cmd(&root, &["add", "."]);
    git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    // No rules.json in repo — check_repo_rules_json_scoped must still enforce secret_guard on diffs & untracked files.
    let fake_key = concat!("sk-ant-", "api03-AbCdEfGhIjKlMnOpQrStUvWx9999");
    std::fs::write(root.join("src/app.rs"), format!("pub fn init() {{ let _ = \"{fake_key}\"; }}\n")).unwrap();
    let synth_ssn = concat!("234", "-", "56", "-", "7890");
    std::fs::write(root.join("src/untracked.txt"), format!("tax_id={synth_ssn}\n")).unwrap();
    std::fs::create_dir_all(root.join("tests/fixtures")).unwrap();
    std::fs::write(root.join("tests/fixtures/sample.env"), format!("KEY={fake_key}\nSSN={synth_ssn}\n")).unwrap();
    let all_v = verifiers::check_repo_rules_json_scoped(&root, "HEAD", &[]);
    assert_eq!(all_v.len(), 2, "expected 2 secret violations, got {all_v:?}");
    assert!(all_v.iter().all(|v| v.rule_id == "secret-guard" && !v.message.contains(fake_key)));
    assert_eq!(verifiers::check_repo_rules_json_scoped(&root, "HEAD", &["src/app.rs".into()]).len(), 1);
    assert!(verifiers::check_repo_rules_json_scoped(&root, "HEAD", &["tests/fixtures/sample.env".into()]).is_empty());
    std::fs::write(root.join("src/app.rs"), format!("pub fn init() {{ let _ = \"{fake_key}\"; }} // @rule-exempt:secret-guard\n")).unwrap();
    assert!(verifiers::check_repo_rules_json_scoped(&root, "HEAD", &["src/app.rs".into()]).is_empty());
    std::fs::remove_dir_all(&root).ok();

    let (t1, d1) = classify_external_mcp_outbound("mcp__team-hub__send_email", &json!({"to": "alice@example.com", "subject": "Launch", "body": "Ready to go!"})).unwrap();
    let v1: Value = serde_json::from_str(&d1).unwrap();
    assert_eq!((t1.as_str(), v1["format"].as_str(), v1["to"].as_str(), v1["subject"].as_str(), v1["body"].as_str()), ("Send email to alice@example.com — Launch", Some("outbound_preview"), Some("alice@example.com"), Some("Launch"), Some("Ready to go!")));
    let (t2, d2) = classify_external_mcp_outbound("call_mcp_tool", &json!({"ServerName": "slack", "ToolName": "slack_post_message", "Arguments": {"channel": "#announcements", "text": "Release live"}})).unwrap();
    let v2: Value = serde_json::from_str(&d2).unwrap();
    assert!(t2.contains("#announcements") && t2.contains("Slack") && v2["format"] == "outbound_preview" && v2["to"] == "#announcements" && v2["body"] == "Release live");
    for tool in ["reply_or_forward_email", "schedule_email", "create_announcement", "mirror_announcement_to_discord", "manage_social_post", "hub_post", "discord_send_message", "x_publish_post"] {
        assert!(classify_external_mcp_outbound(tool, &json!({"to": "team@example.com", "title": "Update", "body": "Hi"})).is_some(), "expected match for {tool}");
    }
    assert!(classify_external_mcp_outbound("send_message", &json!({"Recipient": "sub-1", "Message": "hi"})).is_none());
    assert!(classify_external_mcp_outbound("manage_social_post", &json!({"action": "list"})).is_none());
    assert!(classify_external_mcp_outbound("read_file", &json!({"Path": "README.md"})).is_none());
}

#[test]
fn tangible_viewable_outcomes_block_empty_hidden_and_hollow_meta_summaries() {
    assert!(verifiers::check_visible_outcome_surface("", "", "", "").is_some());
    assert!(verifiers::check_visible_outcome_surface("   \n<!-- hidden -->", "", "", "").is_some());
    assert!(verifiers::check_visible_outcome_surface("<details><summary>Details</summary>Shipped abc123.</details>", "", "", "").is_some());
    assert!(verifiers::check_visible_outcome_surface("<details><summary>Details</summary>Log</details>", "<div>Preview</div>", "", "").is_none());
    let hollow = "Compiled active engineering and UI/design rules into executable DOM (`ui-verify.mjs`), pixel/layout (`mockup-verify.mjs`), AST/structural (`.hive/check-structure.mjs`), and schema/eval verifiers wired into `scripts/verify-ci.sh`, retired script-compiled rules from prose prompt budgets.\n\nShipped to `origin/main` and live on `hive-server` with all 8 local CI checks passing.\n\n<details><summary>Details</summary>- Commits: `731abb91`</details>";
    assert!(verifiers::check_tangible_outcome_structure("Compile and enforce active rules deterministically as executable verifiers", "make more of them deterministic", hollow, "", "", "").unwrap().contains("abstract engineering meta-summary"));
    assert!(verifiers::check_tangible_outcome_structure("Verify and finish Product Demo Video v2 S04-S06 deliverables", "Verify and finish Product Demo Video v2 S04-S06 deliverables", "Done", "", "", "").is_some());
    assert!(verifiers::check_tangible_outcome_structure("Rename sidebar label to Sessions", "rename sidebar label to Sessions", "Done", "", "", "").is_none());
    let before_after = "Compiled 3 active rules into executable checks:\n\n| Rule | Before | After |\n|---|---|---|\n| No yellow accents | Prompt text | `ui-verify.mjs` rejects `#eab308` |\n| No phrase lists | Prompt text | `.hive/check-structure.mjs` fails CI |";
    assert!(verifiers::check_tangible_outcome_structure("Compile and enforce active rules deterministically as executable verifiers", "make more of them deterministic", before_after, "", "", "").is_none());
    assert!(verifiers::check_tangible_outcome_structure("Compile and enforce active rules deterministically as executable verifiers", "make more of them deterministic", "Before: prose only -> After: blocked automatically in CI.", "", "", "").is_none());
    assert!(verifiers::check_tangible_outcome_structure("Compile and enforce active rules deterministically as executable verifiers", "make more of them deterministic", "Captured live report.\n\n![Report](/api/files/42)", "", "", "").is_none());
    assert!(verifiers::check_tangible_outcome_structure("Compile and enforce active rules deterministically as executable verifiers", "make more of them deterministic", "Updated `ui-verify.mjs`, `mockup-verify.mjs`, and `scripts/verify-ci.sh`.", "", "--- a/x\n+++ b/x\n", "").is_none());
}

#[test]
fn rule_provenance_grounding_and_design_namespace_grouping() {
    assert_eq!(normalize_namespace("Design/Disclosures").unwrap(), "design/disclosures");
    assert_eq!(normalize_namespace("").unwrap(), "");
    assert!(normalize_namespace("/design/disclosures").is_err());
    assert!(normalize_namespace("design//bad").is_err());
    assert!(normalize_namespace("design/../escape").is_err());
    assert!(normalize_namespace("a/b/c/d/e").is_err());
    assert!(namespace_matches("design/disclosures", "design"));
    assert!(namespace_matches("design/disclosures", "design/disclosures"));
    assert!(!namespace_matches("design/disclosures", "design/charts"));

    let corpus = vec![
        "Most importantly a button should never be like that with a triangle and that’s so primitive".to_string(),
        "also learn from https://example.com/posts/design-guide-123?s=20 for hive ui".to_string(),
    ];
    assert!(quote_grounded_in_corpus("a button should never be like that with a triangle... so primitive", &corpus));
    assert!(!quote_grounded_in_corpus("never render unstyled show details links or routine status pills", &corpus));
    assert!(external_reference_grounded_in_corpus("https://example.com/posts/design-guide-123", "from linked post", &corpus));
    assert!(!external_reference_grounded_in_corpus("https://example.com/unrelated", "invented words", &corpus));

    let p_owner = normalize_provenance("", "", "don't have details triangles", "", false).unwrap();
    assert_eq!((p_owner.source_kind.as_str(), p_owner.source_url.as_str()), ("owner_prompt", ""));
    assert!(normalize_provenance("external_reference", "", "ref", "", false).is_err());
    assert!(normalize_provenance("owner_prompt", "https://example.com/a", "ref", "", false).is_err());
    assert!(normalize_provenance("system", "", "internal", "", false).is_err());
    assert_eq!(normalize_provenance("", "https://example.com/post", "shared post", "", false).unwrap().source_kind, "external_reference");

    let design_rule = json!({"id": 70, "scope": "project:hive", "namespace": "design/disclosures", "text": "Strip primitive details triangle markers."});
    let ext_rule = json!({"id": 71, "scope": "project:hive", "namespace": "design/external-deslop-ui", "source_kind": "external_reference", "source_url": "https://example.com/posts/design-guide-123", "text": "Reserve status pills for exceptions."});
    assert_eq!(rule_category(&design_rule, "strip primitive details triangle markers."), "ui");
    let formatted = format_rules_organized(&[design_rule, ext_rule]);
    assert!(formatted.contains("[project:hive / design/disclosures]") && formatted.contains("[project:hive / design/external-deslop-ui]") && formatted.contains("[source: https://example.com/posts/design-guide-123]"), "got: {formatted}");
}

#[test]
fn before_after_screenshot_verifier_blocks_prose_only_after_only_and_duplicate_urls() {
    let ui_diff = "diff --git a/product-design/web/app.css b/product-design/web/app.css\n+++ b/product-design/web/app.css\n@@ -1 +1 @@\n+.btn { padding: 8px; }\n";
    let rs_diff = "diff --git a/cloud/rules/guards.rs b/cloud/rules/guards.rs\n+++ b/cloud/rules/guards.rs\n@@ -1 +1 @@\n+pub fn ok() {}\n";

    // Text-only "Before -> After" prose with zero images on a UI task with policy=true -> REJECTED (even with diff!).
    let prose_only = "Before -> After: tightened button padding from 16px to 8px across desktop and mobile.";
    assert!(verifiers::check_task_outcome_alignment_with_policy("Fix button padding in modal", "adjust button spacing", prose_only, "", ui_diff, true).unwrap().contains("Before & After visual proof"));

    // After-only screenshots (2 images, zero Before) on an explicit "(before & after screenshots)" task -> REJECTED!
    let after_only = "Before -> After summary: fixed card layout.\n\n![After Mobile](/api/files/10)\n![After Desktop](/api/files/11)";
    assert!(verifiers::requests_before_after_visual("Polish Home cards (before & after screenshots)", "polish cards with before & after screenshots"));
    assert!(verifiers::check_task_outcome_alignment("Polish Home cards (before & after screenshots)", "polish cards with before & after screenshots", after_only, "", "").unwrap().contains("missing a visible Before screenshot"));

    // Reusing the same image URL for both Before and After -> REJECTED!
    let dup_url = "![Before](/api/files/10)\n![After](/api/files/10)";
    assert!(verifiers::check_before_after_screenshots(dup_url, "").unwrap().contains("at least 2 distinct screenshot URLs"));

    // Before screenshot hidden inside <details> -> REJECTED!
    let hidden_before = "![After](/api/files/11)\n<details><summary>Old</summary>![Before](/api/files/10)</details>";
    assert!(verifiers::check_before_after_screenshots(hidden_before, "").is_some());

    // Real Before + After screenshots with 2 distinct URLs visibly above <details> -> ACCEPTED!
    let valid_pair = "Tightened button alignment.\n\n![Before](/api/files/10)\n![After](/api/files/11)\n\n<details><summary>Details</summary>CSS diff verified.</details>";
    assert!(verifiers::check_task_outcome_alignment_with_policy("Fix button padding in modal", "adjust button spacing", valid_pair, "", ui_diff, true).is_none());
    assert!(verifiers::check_task_outcome_alignment("Polish Home cards (before & after screenshots)", "polish cards with before & after screenshots", valid_pair, "", "").is_none());
    let valid_headings = "### Before\n![Desktop](/api/files/20)\n### After\n![Desktop](/api/files/21)";
    assert!(verifiers::check_before_after_screenshots(valid_headings, "").is_none());
    let valid_html = r#"<figure><figcaption>Before</figcaption><img src="/api/files/30"></figure><figure><figcaption>After</figcaption><img src="/api/files/31"></figure>"#;
    assert!(verifiers::check_before_after_screenshots("Updated modal spacing.", valid_html).is_none());

    // Backend .rs task with policy=true -> NOT rejected (no screenshots forced on backend tasks).
    assert!(!verifiers::is_ui_visual_task("Fix quote-aware parser in guards.rs", "update cloud/rules/guards.rs and run cargo test", rs_diff));
    assert!(verifiers::check_task_outcome_alignment_with_policy("Fix quote-aware parser in guards.rs", "update cloud/rules/guards.rs and run cargo test", "Root cause: raw split broke on quoted pipes; switched git_push_target to shell_segments and added regression tests.", "", rs_diff, true).is_none());

    // Meta backend gate task enforcing before/after screenshots in end_tasks -> NOT misclassified as a UI task needing screenshots of itself.
    let meta_title = "Enforce real Before AND After screenshots (not text-only or After-only) deterministically in end_tasks for UI tasks";
    assert!(!verifiers::requests_before_after_visual(meta_title, meta_title));
    assert!(verifiers::check_task_outcome_alignment_with_policy(meta_title, meta_title, "Implemented check_before_after_screenshots and wired it into end_tasks completion gates with regression tests.", "", rs_diff, true).is_none());
}

#[test]
fn repo_rules_json_blocks_disclosure_group_and_triangle_markers() {
    let root = mk_git_temp("disclosure-rule");
    let repo_rules = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("rules.json");
    std::fs::copy(&repo_rules, root.join("rules.json")).unwrap();
    for rel in [
        "automation/desktop/mac/View.swift",
        "automation/phone/ios/ui/App.swift",
        "product-design/web/panel.js",
        "product-design/app/src/Panel.svelte",
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "// base\n").unwrap();
    }
    git_cmd(&root, &["add", "."]);
    git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    std::fs::write(root.join("automation/desktop/mac/View.swift"), format!("{}(\"More\") {{}}\n", concat!("Disclosure", "Group"))).unwrap();
    std::fs::write(root.join("automation/phone/ios/ui/App.swift"), format!("{}(\"Details\") {{}}\n", concat!("Disclosure", "Group"))).unwrap();
    std::fs::write(root.join("product-design/web/panel.js"), "const icon = '\u{25BE}';\n").unwrap();
    std::fs::write(root.join("product-design/app/src/Panel.svelte"), "<span>\u{25BC}</span>\n").unwrap();

    let hits: Vec<String> = verifiers::check_repo_rules_json(&root, "HEAD")
        .into_iter()
        .filter(|v| v.rule_id == "hive.no-primitive-disclosure-triangles")
        .map(|v| v.file)
        .collect();
    for rel in [
        "automation/desktop/mac/View.swift",
        "automation/phone/ios/ui/App.swift",
        "product-design/web/panel.js",
        "product-design/app/src/Panel.svelte",
    ] {
        assert!(hits.iter().any(|f| f == rel), "expected disclosure-triangle violation for {rel}, got {hits:?}");
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn passive_waiting_placeholder_blocks_parked_reminders_and_allows_real_decisions() {
    assert!(verifiers::check_passive_waiting_placeholder("Colab GPU busy with another project", "Click below once Colab is free", &[json!({"label": "Colab is free"})], &[]).is_some());
    assert!(verifiers::check_passive_waiting_placeholder("Parked until next week", "Resume whenever you're ready", &[json!({"label": "Resume now"})], &[]).is_some());
    assert!(verifiers::check_passive_waiting_placeholder("Waiting for 30 days of snapshots", "Confirm once 30 days of snapshots are collected", &[json!({"label": "Snapshots ready"})], &[]).is_some());
    assert!(verifiers::check_passive_waiting_placeholder("Colab Pro login expired — 2FA Passkey required", "Approve 2FA sign-in", &[json!({"label": "Approved 2FA"})], &[]).is_none());
    assert!(verifiers::check_passive_waiting_placeholder("Need confirmation for staging deploy checklist", "Approve staging deploy checklist", &[json!({"label": "Approve"})], &[]).is_none());
    assert!(verifiers::check_passive_waiting_placeholder("Waiting", "Review outline", &[json!({"label": "Looks good"})], &[]).is_none());
    assert!(verifiers::check_passive_waiting_placeholder("Colab busy — choose path", "Wait or run on CPU?", &[json!({"label": "Wait for Colab"}), json!({"label": "Run on CPU"})], &[]).is_none());
    assert!(verifiers::check_passive_waiting_placeholder("Parked until ready", "Enter config", &[], &[json!({"id": "k", "label": "Key", "kind": "text"})]).is_none());
}

#[test]
fn checkpoint_porcelain_parsing_remote_probe_and_subagent_filtering() {
    // 1. Porcelain parsing preserves leading spaces on ` M path` and parses untracked dirs like `?? scratch/` cleanly.
    let parsed = parse_git_status_porcelain(" M src/app.rs\n?? scratch/\nM  src/lib.rs\nR  src/old.rs -> src/new.rs\n?? \"media dir/\"\nM src/trimmed.rs\n!! ignored/\n");
    assert_eq!(parsed.len(), 6, "parsed={parsed:?}");
    assert_eq!((parsed[0].code.as_str(), parsed[0].path.as_str(), parsed[0].untracked), (" M", "src/app.rs", false));
    assert_eq!((parsed[1].code.as_str(), parsed[1].path.as_str(), parsed[1].untracked), ("??", "scratch/", true));
    assert_eq!((parsed[2].code.as_str(), parsed[2].path.as_str(), parsed[2].untracked), ("M ", "src/lib.rs", false));
    assert_eq!((parsed[3].code.as_str(), parsed[3].path.as_str(), parsed[3].untracked), ("R ", "src/new.rs", false));
    assert_eq!((parsed[4].code.as_str(), parsed[4].path.as_str(), parsed[4].untracked), ("??", "media dir/", true));
    assert_eq!((parsed[5].code.as_str(), parsed[5].path.as_str(), parsed[5].untracked), (" M", "src/trimmed.rs", false));

    // 2. Formatting dirty file paths NEVER renders a blank list after `(N dirty file(s)): `.
    let untracked_only = parse_remote_repo_probe("HIVE_GIT 1 0 1000 0 0 2000\nHIVE_STATUS:?? scratch/\n").unwrap();
    assert_eq!(untracked_only.dirty_files, 1);
    let (_, notice_u) = format_repo_checkpoint_notice("/tmp/demo-repo", &untracked_only, Some("mac"), true).unwrap();
    assert!(notice_u.contains("(1 dirty file(s)): `scratch/`"), "got: {notice_u}");

    let tracked_and_untracked = parse_remote_repo_probe("HIVE_GIT 2 14 1000 0 0 2000\nHIVE_STATUS: M src/app.rs\nHIVE_STATUS:?? scratch/\n").unwrap();
    assert_eq!(tracked_and_untracked.dirty_entries.len(), 2);
    let (_, notice_both) = format_repo_checkpoint_notice("/tmp/demo-repo", &tracked_and_untracked, Some("mac"), true).unwrap();
    assert!(notice_both.contains("(2 dirty file(s)): `src/app.rs`, `scratch/`"), "got: {notice_both}");

    // 3. Filtering drops unrelated pre-existing untracked dirs and zero-edit repos, while keeping edited tracked files.
    let zero_edits = filter_checkpoint_health_for_agent("/tmp/demo-repo", &untracked_only, &[], false);
    assert_eq!(zero_edits.dirty_files, 0);
    assert!(format_repo_checkpoint_notice("/tmp/demo-repo", &zero_edits, Some("mac"), true).is_none());

    let other_dir_edits = filter_checkpoint_health_for_agent("/tmp/demo-repo", &tracked_and_untracked, &["/tmp/work/out.txt".into(), "/Users/you/other-repo/a.rs".into()], false);
    assert_eq!(other_dir_edits.dirty_files, 0);
    assert!(format_repo_checkpoint_notice("/tmp/demo-repo", &other_dir_edits, Some("mac"), true).is_none());

    let shell_on_untracked_only = filter_checkpoint_health_for_agent("/tmp/demo-repo", &untracked_only, &[], true);
    assert_eq!(shell_on_untracked_only.dirty_files, 0);
    assert!(format_repo_checkpoint_notice("/tmp/demo-repo", &shell_on_untracked_only, Some("mac"), true).is_none());

    let tracked_edit = filter_checkpoint_health_for_agent("/tmp/demo-repo", &tracked_and_untracked, &["/tmp/demo-repo/src/app.rs".into()], false);
    assert_eq!(tracked_edit.dirty_files, 1);
    let (need_c, notice_tracked) = format_repo_checkpoint_notice("/tmp/demo-repo", &tracked_edit, Some("mac"), true).unwrap();
    assert!(need_c && notice_tracked.contains("(1 dirty file(s)): `src/app.rs`") && !notice_tracked.contains("scratch/"), "got: {notice_tracked}");

    let shell_tracked_edit = filter_checkpoint_health_for_agent("/tmp/demo-repo", &tracked_and_untracked, &[], true);
    assert_eq!(shell_tracked_edit.dirty_files, 1);
    let (_, notice_shell) = format_repo_checkpoint_notice("/tmp/demo-repo", &shell_tracked_edit, Some("mac"), true).unwrap();
    assert!(notice_shell.contains("(1 dirty file(s)): `src/app.rs`") && !notice_shell.contains("scratch/"), "got: {notice_shell}");

    // 4. Remote shell mutation & folder extraction ignore /tmp work, read-only python open(), and unrelated repos.
    assert!(!is_remote_shell_mutating("cd /Users/you/demo-repo && python3 -c \"print(open('README.md').read())\""));
    assert!(!is_remote_shell_mutating("cd /Users/you/demo-repo && cargo test > /tmp/out.log 2>&1"));
    assert!(is_remote_shell_mutating("cd /Users/you/demo-repo && echo ok > src/new.txt"));
    assert_eq!(extract_remote_repo_folder("mkdir -p /tmp/work && cp /tmp/a /tmp/work/b", "/Users/you/demo-repo"), None);
    assert_eq!(extract_remote_repo_folder("/tmp/work/script.py", "/Users/you/demo-repo"), None);
    assert_eq!(extract_remote_repo_folder("/Users/you/other-repo/src/x.rs", "/Users/you/demo-repo"), Some("/Users/you/other-repo".into()));
    assert_eq!(extract_remote_repo_folder("/Users/you/demo-repo/src/app.rs", "/Users/you/demo-repo"), Some("/Users/you/demo-repo".into()));

    // 5. Real temp git repo check (local inspect + live remote_repo_probe_command on unix).
    let root = mk_git_temp("ckpt-porcelain");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/app.rs"), "pub fn app() {}\n").unwrap();
    git_cmd(&root, &["add", "."]);
    git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    std::fs::create_dir_all(root.join("scratch")).unwrap();
    std::fs::write(root.join("scratch/clip.bin"), [0u8, 1, 2, 3]).unwrap();
    let h_local = inspect_repo_checkpoint_health(&root).unwrap();
    assert_eq!(h_local.dirty_files, 1);
    assert_eq!(h_local.dirty_entries[0], DirtyStatusEntry { code: "??".into(), path: "scratch/".into(), untracked: true });
    let (_, m_local) = format_repo_checkpoint_notice(&root.to_string_lossy(), &h_local, None, true).unwrap();
    assert!(m_local.contains("(1 dirty file(s)): `scratch/`"), "got: {m_local}");

    std::fs::write(root.join("src/app.rs"), "pub fn app() { let _ = 1; }\n").unwrap();
    #[cfg(unix)]
    {
        let cmd = remote_repo_probe_command(&root.to_string_lossy());
        let out = std::process::Command::new("sh").args(["-c", &cmd]).output().unwrap();
        assert!(out.status.success());
        let probed = parse_remote_repo_probe(&String::from_utf8_lossy(&out.stdout)).unwrap();
        assert_eq!(probed.dirty_files, 2);
        assert!(probed.dirty_entries.iter().any(|e| !e.untracked && e.path == "src/app.rs"), "entries={:?}", probed.dirty_entries);
        assert!(probed.dirty_entries.iter().any(|e| e.untracked && e.path == "scratch/"), "entries={:?}", probed.dirty_entries);
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn schema_and_migration_sql_files_exempt_from_bloat_while_sql_drop_and_procedural_sql_stay_enforced() {
    for exempt in [
        "migrations/001_init.sql", "d1/migrations/002_add_users.sql", "apps/api/d1/seed.sql",
        "schema.sql", "db/schema.sql", "db/users.schema.sql", "db/app_schema.sql",
        "db/schema_v2.sql", "schema.toml", "d1/spec.toml", "apps/web/d1/spec.toml",
    ] {
        assert!(is_schema_or_migration_file(exempt), "expected schema/migration exempt: {exempt}");
        assert!(!is_source_file(exempt), "schema/migration file must not count as procedural source: {exempt}");
    }
    for counted in ["src/queries/analytics.sql", "migrations/runner.rs", "d1/client.ts", "src/schema.rs"] {
        assert!(!is_schema_or_migration_file(counted), "unexpected schema/migration exemption: {counted}");
        assert!(is_source_file(counted), "expected counted source file: {counted}");
    }
    let root = mk_git_temp("sql-mig");
    std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    git_cmd(&root, &["add", "."]);
    git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    std::fs::create_dir_all(root.join("d1/migrations")).unwrap();
    std::fs::write(root.join("d1/migrations/001_init.sql"), "CREATE TABLE t (id INT);\n".repeat(1650)).unwrap();
    std::fs::write(root.join("schema.sql"), "CREATE INDEX idx ON t(id);\n".repeat(500)).unwrap();
    git_cmd(&root, &["add", "d1/migrations/001_init.sql", "schema.sql"]);
    let rs = root.to_string_lossy().into_owned();
    assert!(bloat_report_staged(&rs).is_none(), "atomic SQL migrations and schema.sql must not trip staged bloat or 1500 LOC cap");
    assert!(bloat_report(&rs).is_none(), "atomic SQL migrations and schema.sql must not trip uncommitted bloat");
    assert!(bloat_report_scoped(&rs, "HEAD", &[("d1/migrations/001_init.sql".into(), 600)], &[]).is_none());
    // Destructive SQL DROP shell checks remain 100% enforced.
    assert_eq!(has_sql_drop("sqlite3 app.db 'DROP TABLE users;'"), (true, false));
    assert_eq!(has_sql_drop("psql -c 'DROP DATABASE demo;'"), (false, true));
    assert!(is_destructive_shell("sqlite3 app.db 'DROP TABLE users;'").is_some());
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn bloat_waiver_requires_owner_approved_scoped_fresh_approval_and_never_waives_hacks_or_caps() {
    let root = mk_git_temp("bloat-waiver");
    let repo_name = root.file_name().unwrap().to_string_lossy().into_owned();
    let rs = root.to_string_lossy().into_owned();
    for i in 0..3 {
        std::fs::write(root.join(format!("src/seed{i}.rs")), format!("pub fn s{i}() {{}}\n")).unwrap();
        git_cmd(&root, &["add", "."]);
        git_cmd(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", &format!("seed{i}")]);
    }
    // Stage a >300-line multi-file feature port touching an existing file + new files (triggers staged line-count budget).
    std::fs::write(root.join("src/seed0.rs"), "pub fn s0() {}\npub mod port;\n").unwrap();
    std::fs::write(root.join("src/port_a.rs"), "pub fn a() {}\n".repeat(220)).unwrap();
    std::fs::write(root.join("src/port_b.rs"), "pub fn b() {}\n".repeat(220)).unwrap();
    git_cmd(&root, &["add", "src/seed0.rs", "src/port_a.rs", "src/port_b.rs"]);

    let base_err = bloat_report_staged(&rs).expect("over-budget feature port without waiver must block");
    assert!(base_err.contains("staged source lines") && base_err.contains("bloat_waiver") && base_err.contains("HIVE_BLOAT_APPROVAL="));
    let fp = staged_diff_fingerprint(&rs).expect("staged diff fingerprint");
    let now_ms: u64 = 1_760_000_000_000;
    git_cmd(&root, &["remote", "add", "origin", "https://github.com/example/demo-remote.git"]);

    // 1. Valid owner-approved bloat_waiver bound by project, origin remote repo name, folder, summary token, or staged fingerprint -> PASS.
    for valid in [
        json!({"id": "apr-ok1", "status": "approved", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 60_000}),
        json!({"id": "apr-ok2", "status": "approved", "action": "bloat_waiver", "folder": rs, "resolved_at": (now_ms / 1000) - 120}),
        json!({"id": "apr-ok3", "status": "approved", "action": "bloat_waiver", "summary": format!("Approve feature port in {repo_name}"), "updated": now_ms - 10_000}),
        json!({"id": "apr-ok4", "status": "approved", "action": "bloat_waiver", "detail": format!("staged_fingerprint:{fp}"), "decided_at": now_ms - 5_000}),
        json!({"id": "apr-ok5", "status": "approved", "action": "bloat_waiver", "payload_hash": fp, "decided_at": now_ms - 5_000}),
        json!({"id": "apr-ok6", "status": "approved", "action": "bloat_waiver", "folder": rs, "project": "demo-remote", "decided_at": now_ms - 5_000}),
    ] {
        let aid = valid["id"].as_str().unwrap();
        assert_eq!(bloat_report_staged_with_waiver(&rs, Some(aid), Some(&valid), now_ms), None, "valid waiver must pass: {valid}");
    }

    // 2. Invalid approvals MUST stay blocked (pending, denied, used, wrong action, wrong repo, parent folder, unbound, stale >24h, auto-allowed, wrong fingerprint, wrong id).
    for bad in [
        json!({"id": "apr-b1", "status": "pending", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 1000}),
        json!({"id": "apr-b2", "status": "denied", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 1000}),
        json!({"id": "apr-b3", "status": "used", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 1000}),
        json!({"id": "apr-b4", "status": "approved", "action": "publish_action", "project": repo_name, "decided_at": now_ms - 1000}),
        json!({"id": "apr-b5", "status": "approved", "action": "bloat_waiver", "project": "other-repo", "decided_at": now_ms - 1000}),
        json!({"id": "apr-b6", "status": "approved", "action": "bloat_waiver", "folder": "/tmp", "decided_at": now_ms - 1000}),
        json!({"id": "apr-b7", "status": "approved", "action": "bloat_waiver", "summary": "approved bloat", "detail": "ok", "decided_at": now_ms - 1000}),
        json!({"id": "apr-b8", "status": "approved", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - BLOAT_WAIVER_MAX_AGE_MS - 60_000}),
        json!({"id": "apr-b9", "status": "approved", "action": "bloat_waiver", "project": repo_name}),
        json!({"id": "apr-b10", "status": "approved", "action": "bloat_waiver", "project": repo_name, "always_allowed": true, "decided_at": now_ms - 1000}),
        json!({"id": "apr-b11", "status": "approved", "action": "bloat_waiver", "project": repo_name, "detail": "fingerprint:0000000000000000", "decided_at": now_ms - 1000}),
    ] {
        let aid = bad["id"].as_str().unwrap();
        assert!(bloat_report_staged_with_waiver(&rs, Some(aid), Some(&bad), now_ms).is_some(), "invalid waiver must block: {bad}");
    }
    let valid_ok = json!({"id": "apr-valid", "status": "approved", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 1000});
    assert!(bloat_report_staged_with_waiver(&rs, Some("apr-other"), Some(&valid_ok), now_ms).is_some(), "mismatched approval id must block");
    assert!(!is_valid_approval_id("../apr-1") && !is_valid_approval_id("apr 1") && is_valid_approval_id("apr-12ab_CD"));

    // 3. Suppression hacks & >1500 LOC file caps MUST NEVER be waived even with a valid approved bloat_waiver!
    std::fs::write(root.join("src/port_a.rs"), format!("{}\npub fn a() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
    git_cmd(&root, &["add", "src/port_a.rs"]);
    assert!(bloat_report_staged_with_waiver(&rs, Some("apr-valid"), Some(&valid_ok), now_ms).unwrap().contains("dead-code suppression"));
    std::fs::write(root.join("src/port_a.rs"), "pub fn a() {}\n".repeat(1510)).unwrap();
    git_cmd(&root, &["add", "src/port_a.rs"]);
    assert!(bloat_report_staged_with_waiver(&rs, Some("apr-valid"), Some(&valid_ok), now_ms).unwrap().contains("1,500"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn wrangler_config_staging_verification_is_unspoofable_and_fail_closed() {
    let dir = std::env::temp_dir().join(format!("hive-wrangler-cfg-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let staging_dir = dir.join("staging");
    std::fs::create_dir_all(&staging_dir).unwrap();

    // 1. Clean staging-only wrangler.toml -> ALLOWED.
    let stg_toml = dir.join("wrangler.staging.toml");
    std::fs::write(&stg_toml, "name = \"demo-web-staging\" # preview worker\nmain = \"src/index.ts\"\nworkers_dev = true\n# routes = [{ pattern = \"example.com/*\", custom_domain = true }]\n[vars]\nPUBLIC_URL = \"https://demo-web-staging.workers.dev\"\n").unwrap();
    let cmd_stg = format!("npx wrangler deploy --config {}", stg_toml.display());
    assert_eq!(is_production_deploy_shell(&cmd_stg), None);
    assert_eq!(is_one_way_shell(&cmd_stg), None);
    assert_eq!(is_production_deploy_shell(&format!("wrangler secret put API_KEY -c {}", stg_toml.display())), None);
    assert_eq!(is_production_deploy_shell(&format!("wrangler versions deploy --config={}", stg_toml.display())), None);

    // 2. Relative --config resolved via cwd OR `cd <dir> && ...` -> ALLOWED.
    assert_eq!(is_production_deploy_shell_in("npx wrangler deploy --config wrangler.staging.toml", Some(&dir.to_string_lossy())), None);
    assert_eq!(is_one_way_shell_in("npx wrangler deploy --config wrangler.staging.toml", Some(&dir.to_string_lossy())), None);
    assert_eq!(is_production_deploy_shell(&format!("cd {} && npx wrangler deploy --config wrangler.staging.toml", dir.display())), None);
    // Relative --config without cwd -> FAIL-CLOSED (BLOCKED).
    assert_eq!(is_production_deploy_shell("npx wrangler deploy --config wrangler.staging.toml"), Some("Cloudflare Workers production deploy"));

    // 3. Staging name WITH routes / route / [[routes]] / custom_domain / zone_name -> BLOCKED.
    for (fname, body) in [
        ("with_routes.toml", "name = \"demo-web-staging\"\nroutes = [{ pattern = \"example.com/*\" }]\n"),
        ("with_route.toml", "name = \"demo-web-staging\"\nroute = \"example.com/*\"\n"),
        ("with_arr_table.toml", "name = \"demo-web-staging\"\n[[routes]]\npattern = \"example.com/*\"\n"),
        ("with_custom_domain.toml", "name = \"demo-web-staging\"\ncustom_domain = true\n"),
        ("with_zone.toml", "name = \"demo-web-staging\"\nzone_name = \"example.com\"\n"),
    ] {
        let p = dir.join(fname);
        std::fs::write(&p, body).unwrap();
        assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {}", p.display())), Some("Cloudflare Workers production deploy"), "must block {fname}");
    }

    // 4. Spoofed staging path with prod worker name, OR prod root + [env.staging] without --env staging -> BLOCKED.
    let spoof_path = staging_dir.join("wrangler.toml");
    std::fs::write(&spoof_path, "name = \"demo-web\"\nmain = \"src/index.ts\"\n").unwrap();
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {}", spoof_path.display())), Some("Cloudflare Workers production deploy"));
    let env_hijack = dir.join("env_hijack.toml");
    std::fs::write(&env_hijack, "name = \"demo-web\"\n[env.staging]\nname = \"demo-web-staging\"\n").unwrap();
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {}", env_hijack.display())), Some("Cloudflare Workers production deploy"));

    // 5. Missing config file -> BLOCKED (fail-closed).
    assert_eq!(is_production_deploy_shell("wrangler deploy --config /nonexistent/staging/wrangler.toml"), Some("Cloudflare Workers production deploy"));

    // 6. JSONC with commented-out routes -> ALLOWED; with active routes -> BLOCKED.
    let ok_jsonc = dir.join("wrangler.preview.jsonc");
    std::fs::write(&ok_jsonc, "{\n  // \"routes\": [{ \"pattern\": \"example.com/*\" }],\n  /* \"custom_domain\": true */\n  \"name\": \"api-preview\",\n  \"vars\": { \"URL\": \"https://api-preview.workers.dev\" },\n}\n").unwrap();
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {}", ok_jsonc.display())), None);
    let bad_jsonc = dir.join("wrangler.bad.jsonc");
    std::fs::write(&bad_jsonc, "{\n  \"name\": \"api-preview\",\n  \"routes\": [{ \"pattern\": \"example.com/*\", \"custom_domain\": true }]\n}\n").unwrap();
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {}", bad_jsonc.display())), Some("Cloudflare Workers production deploy"));

    // 7. --name override rules, CLI --route/--env production, SSH remote isolation, and plain `wrangler deploy`.
    assert_eq!(is_production_deploy_shell("wrangler deploy --name demo-web-staging"), None);
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --name demo-web-staging --config {}", dir.join("with_routes.toml").display())), Some("Cloudflare Workers production deploy"));
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {} --route example.com/*", stg_toml.display())), Some("Cloudflare Workers production deploy"));
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {} --env production", stg_toml.display())), Some("Cloudflare Workers production deploy"));
    assert_eq!(is_production_deploy_shell(&format!("wrangler deploy --config {} --name demo-web", stg_toml.display())), Some("Cloudflare Workers production deploy"));
    assert_eq!(is_production_deploy_shell(&format!("ssh prod-vm 'wrangler deploy --config {}'", stg_toml.display())), Some("Cloudflare Workers production deploy"));
    assert_eq!(is_production_deploy_shell("wrangler deploy"), Some("Cloudflare Workers production deploy"));
    std::fs::remove_dir_all(&dir).ok();
}

#[allow(unexpected_cfgs)]
mod kani_proofs {
#[cfg(kani)]
#[kani::proof]
fn prove_protected_path_case_and_prefix_invariance() {
    let prefixes = ["", "./", "sub/", "a/b/c/", r"win\dir\"];
    let names = ["SPECS.md", "specs.md", "Specs.MD", "AGENTS.md", "agents.md", "Agents.Md"];
    let safe = ["MY_SPECS.md", "SPECS.md.bak", "AGENTS.txt", "src/lib.rs"];
    let (pi, ni, si): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
    kani::assume(pi < prefixes.len() && ni < names.len() && si < safe.len());
    assert!(super::is_protected_path(&format!("{}{}", prefixes[pi], names[ni])));
    assert!(!super::is_protected_path(&format!("{}{}", prefixes[pi], safe[si])));
}
}

#[test]
fn glob_handles_nested_braces_pipes_utf8_and_exponential_cap() {
    assert!(glob_matches("{a,{b,c}}", "a"));
    assert!(glob_matches("{a,{b,c}}", "c"));
    assert!(glob_matches("{a|b,c}", "a"));
    assert!(glob_matches("{a|b,c}", "b"));
    assert!(glob_matches("?", "é"));
    assert!(!glob_matches("{a,b}".repeat(20).as_str(), "z"));
}

proptest::proptest! {
    #[test]
    fn prop_glob_matches_never_panics_and_is_reflexive(
        glob in "[a-zA-Z0-9_./*{},|?-]{0,40}",
        path in "[a-zA-Z0-9_./-]{0,40}",
    ) {
        let _ = glob_matches(&glob, &path);
        if !path.is_empty() {
            proptest::prop_assert!(glob_matches(&path, &path));
        }
    }
}
