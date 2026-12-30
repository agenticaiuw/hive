use super::budget::untracked_lines_in;
use super::*;
use std::process::Command;

fn mk_repo(tag: &str, files: &[(&str, &str)]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("hive-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
    for (rel, body) in files { let p = dir.join(rel); if let Some(par) = p.parent() { std::fs::create_dir_all(par).unwrap(); } std::fs::write(p, body).unwrap(); }
    for a in [&["init", "-q"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["add", "."], &["commit", "-qm", "init"]] { assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success()); }
    let ds = dir.to_string_lossy().into_owned(); (dir, ds)
}

#[test]
fn scoped_isolation_test_exclusion_and_source_filtering() {
    for t in ["src/a.test.ts", "src/a.spec.js", "src/a_test.rs", "src/a_tests.rs", "cloud/tests/e2e.rs", "cloud/server/hive/tests_gates.rs", "app/ChatTests.swift", "web/__tests__/nav.tsx", "cloud/rules/tests.rs"] { assert!(is_test_source_file(t), "{t}"); }
    for p in ["src/bloat.rs", "src/contest.rs", "src/latest.ts", "src/manifest.rs", "app/Chat.swift", "web/chat.js"] { assert!(!is_test_source_file(p), "{p}"); }
    for s in ["src/lib.rs", "app/Main.swift", "web/app.js", "web/m.mjs", "web/c.cjs", "web/i.html", "web/a.css", "s.sh", "m.go"] { assert!(is_source_file(s), "{s}"); }
    for d in ["addons/demo.hive-addon.json", "README.md", "n.txt", "c.xml", "c.yaml", "c.yml", "Cargo.toml", "Cargo.lock", "i.svg", "b.min.js"] { assert!(!is_source_file(d), "{d}"); }
    let (dir, ds) = mk_repo("scoped-iso", &[("src/mine.rs", "pub fn a() {}\n"), ("src/sib1.rs", "pub fn s1() {}\n"), ("src/sib2.rs", "pub fn s2() {}\n"), ("src/sib3.rs", "pub fn s3() {}\n")]);
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
    for i in 1..=2 { std::fs::write(dir.join(format!("src/seed{i}.rs")), "pub fn s() {}\n").unwrap(); git(&["add", "."]); git(&["commit", "-qm", &format!("s{i}")]); }
    for s in ["src/sib1.rs", "src/sib2.rs", "src/sib3.rs"] { std::fs::write(dir.join(s), format!("{}\n{}", concat!("#[allow(", "dead_", "code)]"), "pub fn x() {}\n".repeat(500))).unwrap(); }
    std::fs::write(dir.join("src/huge_sib.rs"), "pub fn u() {}\n".repeat(1600)).unwrap();
    assert!(bloat_report(&ds).is_some());
    let mine_abs = dir.join("src/mine.rs").to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("tests")).unwrap(); std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::write(dir.join("src/mine.rs"), "pub fn a() {}\n".repeat(120)).unwrap();
    std::fs::write(dir.join("tests/regression.rs"), "fn r() {}\n".repeat(450)).unwrap();
    std::fs::write(dir.join("app/ChatTests.swift"), "func testA() {}\n".repeat(400)).unwrap();
    let sc = vec![mine_abs.clone(), "tests/regression.rs".into(), "app/ChatTests.swift".into()];
    assert!(bloat_report_scoped(&ds, "HEAD", &[(mine_abs.clone(), 10)], &sc).is_none() && bloat_report_scoped(&ds, "HEAD", &[("tests/regression.rs".into(), 320)], &sc).is_none());
    assert!(bloat_report_scoped(&ds, "HEAD", &[(mine_abs, 260)], &sc).is_some() && bloat_report_scoped(&ds, "HEAD", &[("tests/regression.rs".into(), 1200)], &sc).unwrap().contains("1,500"));
    std::fs::write(dir.join("tests/regression.rs"), format!("{}\nfn r() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
    assert!(bloat_report_scoped(&ds, "HEAD", &[], &sc).unwrap().contains("dead-code suppression"));
    std::fs::write(dir.join("tests/regression.rs"), "fn r() {}\n".repeat(1510)).unwrap();
    assert!(bloat_report_scoped(&ds, "HEAD", &[], &sc).unwrap().contains("1,500"));
    std::fs::write(dir.join("GUIDE.md"), "doc\n".repeat(500)).unwrap();
    assert_eq!(untracked_lines_in(&ds, Some(&["GUIDE.md".into()].into_iter().collect())), 0);
    assert_eq!((git_commit_target("git commit -m \"feat: -a\"", "/r"), git_commit_target("git commit -ma", "/r"), git_commit_target("git commit -am x", "/r"), git_commit_target("git -C /o commit --all", "/r"), git_commit_target("echo 'git commit -a'", "/r")), (Some(("/r".into(), false)), Some(("/r".into(), false)), Some(("/r".into(), true)), Some(("/o".into(), true)), None));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clean_commits_reset_modular_files_allowed_monolith_and_merge_guards_enforced() {
    let mono = (0..1050).map(|i| format!("pub fn m{i}() -> i32 {{ {i} }}\n")).collect::<String>();
    let (dir, ds) = mk_repo("mono-merge", &[("src/monolith.rs", &mono), ("src/base.rs", "pub fn a() {}\n")]);
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
    for i in 1..=2 { std::fs::write(dir.join(format!("src/c{i}.rs")), format!("pub fn c{i}() {{}}\n")).unwrap(); git(&["add", "."]); git(&["commit", "-qm", &format!("c{i}")]); }
    let main_br = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "--abbrev-ref", "HEAD"]).output().unwrap().stdout).trim().to_string();
    let base_sha = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
    for f in ["src/mod_a.rs", "src/mod_b.rs", "src/mod_c.rs"] { std::fs::write(dir.join(f), "pub fn f() {}\n".repeat(220)).unwrap(); git(&["add", f]); assert!(bloat_report_staged(&ds).is_none()); git(&["commit", "-qm", f]); }
    assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none());
    for f in ["src/part1.rs", "src/part2.rs"] { std::fs::write(dir.join(f), "pub fn p() {}\n".repeat(210)).unwrap(); }
    assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none());
    git(&["add", "src/part1.rs", "src/part2.rs"]); assert!(bloat_report_staged(&ds).is_none());
    git(&["reset", "-q", "HEAD", "src/part1.rs", "src/part2.rs"]); let _ = std::fs::remove_file(dir.join("src/part1.rs")); let _ = std::fs::remove_file(dir.join("src/part2.rs"));
    assert!(bloat_report_scoped(&ds, "HEAD", &[("src/monolith.rs".into(), 85)], &[]).unwrap().contains("1,000"));
    std::fs::write(dir.join("src/monolith.rs"), format!("{mono}{}", (0..90).map(|i| format!("pub fn e{i}() -> i32 {{ {i} }}\n")).collect::<String>())).unwrap();
    assert!(bloat_report_scoped(&ds, "HEAD", &[], &[]).unwrap().contains("1,000"));
    git(&["add", "src/monolith.rs"]); assert!(bloat_report_staged(&ds).unwrap().contains("1,000"));
    git(&["reset", "-q", "HEAD", "src/monolith.rs"]); git(&["checkout", "HEAD", "--", "src/monolith.rs"]);
    std::fs::write(dir.join("src/normal.rs"), "pub fn n() {}\n".repeat(360)).unwrap(); git(&["add", "src/normal.rs"]);
    assert!(bloat_report_staged(&ds).unwrap().contains("staged source lines"));
    git(&["reset", "-q", "HEAD", "src/normal.rs"]); let _ = std::fs::remove_file(dir.join("src/normal.rs"));
    git(&["checkout", "-qb", "upstream-pr"]); std::fs::write(dir.join("src/up.rs"), "pub fn u() {}\n".repeat(380)).unwrap(); git(&["add", "src/up.rs"]); git(&["commit", "-qm", "up"]);
    git(&["checkout", "-q", &main_br]); std::fs::write(dir.join("src/local.rs"), "pub fn l() {}\n").unwrap(); git(&["add", "src/local.rs"]); git(&["commit", "-qm", "loc"]);
    git(&["merge", "--no-commit", "--no-ff", "upstream-pr"]);
    assert!(git_merge_in_progress(&ds) && bloat_report_staged(&ds).is_none() && bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none() && bloat_report_scoped(&ds, &base_sha, &[("src/local.rs".into(), 260)], &[]).unwrap().contains("250"));
    std::fs::write(dir.join("src/local.rs"), format!("{}\npub fn l() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap(); git(&["add", "src/local.rs"]);
    assert!(bloat_report_staged(&ds).unwrap().contains("dead-code suppression") && bloat_report_scoped(&ds, &base_sha, &[], &[]).unwrap().contains("dead-code suppression"));
    git(&["checkout", "HEAD", "--", "src/local.rs"]); std::fs::write(dir.join("src/local.rs"), "pub fn l() {}\n".repeat(1510)).unwrap(); git(&["add", "src/local.rs"]);
    assert!(bloat_report_staged(&ds).unwrap().contains("1,500") && bloat_report_scoped(&ds, &base_sha, &[], &[]).unwrap().contains("1,500"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repo_checkpoint_health_and_remote_probe_format_exact_commands() {
    let (dir, ds) = mk_repo("ckpt-health", &[("src/a.rs", "pub fn a() {}\n")]);
    let h0 = inspect_repo_checkpoint_health(&dir).unwrap();
    assert!(h0.dirty_files == 0 && format_repo_checkpoint_notice(&ds, &h0, None, false).is_none());
    std::fs::write(dir.join("src/a.rs"), "pub fn a() {}\n".repeat(260)).unwrap();
    let h1 = inspect_repo_checkpoint_health(&dir).unwrap();
    let (nc, msg) = format_repo_checkpoint_notice(&ds, &h1, None, false).unwrap();
    assert!(nc && h1.dirty_lines >= 250 && msg.contains(&format!("git -C \"{ds}\"")) && msg.contains("uncommitted lines"));
    let stale = RepoCheckpointHealth { dirty_files: 2, dirty_lines: 20, secs_since_last_commit: Some(15 * 3600), commits_ahead: 12, secs_since_last_push: Some(5 * 3600), ..Default::default() };
    let (nc2, m2) = format_repo_checkpoint_notice("/Users/you/demo-app", &stale, Some("mac"), false).unwrap();
    assert!(nc2 && m2.contains("15h") && m2.contains("mac_shell") && m2.contains("12 commits ahead") && m2.contains("NEVER force-push"));
    let pr = parse_remote_repo_probe("HIVE_GIT 9 310 1000 11 2000 60000\n").unwrap();
    assert_eq!((pr.dirty_files, pr.dirty_lines, pr.commits_ahead, pr.secs_since_last_commit, pr.secs_since_last_push), (9, 310, 11, Some(59000), Some(58000)));
    assert!(!is_remote_shell_mutating("git -C /Users/you/demo-app status && cargo test") && !is_remote_shell_mutating("git -C /Users/you/demo-app commit -m 'ok'") && is_remote_shell_mutating("cd /Users/you/demo-app && sed -i '' 's/a/b/' src/app.rs"));
    assert_eq!((extract_remote_repo_folder("git -C /Users/you/demo-app status", ""), extract_remote_repo_folder("/Users/you/demo-app/src/lib.rs", "")), (Some("/Users/you/demo-app".into()), Some("/Users/you/demo-app".into())));
    let _ = std::fs::remove_dir_all(&dir);
}
