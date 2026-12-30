use crate::config::load_env_file;
use crate::git::{build_fetch_refspecs, build_fetch_remotes};
use crate::upload::urlencoding_minimal;
use std::fs;

#[test]
fn env_loader_parses_comments_and_quotes() {
    let dir = std::env::temp_dir().join(format!("hive-builder-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join("test.env");
    fs::write(&p, "# comment\nHIVE_BUILDER_TOKEN=\"tok123\"\nHIVE_RELEASES_URL=https://hive-releases.pages.dev\n").unwrap();
    let m = load_env_file(&p);
    assert_eq!(m.get("HIVE_BUILDER_TOKEN").map(String::as_str), Some("tok123"));
    assert_eq!(m.get("HIVE_RELEASES_URL").map(String::as_str), Some("https://hive-releases.pages.dev"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn urlencoding_encodes_slashes_and_spaces() {
    assert_eq!(urlencoding_minimal("v/abc/Hive Mac.dmg"), "v%2Fabc%2FHive%20Mac.dmg");
}

#[test]
fn build_fetch_refspecs_handles_pr_and_branch() {
    assert_eq!(
        build_fetch_refspecs("deadbeef", "refs/heads/main", 0),
        vec!["refs/heads/main", "deadbeef"]
    );
    assert_eq!(
        build_fetch_refspecs("deadbeef", "refs/pull/42/merge", 42),
        vec!["+refs/pull/42/head:refs/remotes/origin/pr-42", "refs/heads/main", "deadbeef"]
    );
}

#[test]
fn build_fetch_remotes_uses_real_origin_url_not_local_clone_alias() {
    assert_eq!(
        build_fetch_remotes("https://github.com/agenticaiuw/hive.git"),
        vec![("https://github.com/agenticaiuw/hive.git".to_string(), false)]
    );
    assert_eq!(
        build_fetch_remotes("git@github.com:agenticaiuw/hive.git"),
        vec![
            ("git@github.com:agenticaiuw/hive.git".to_string(), true),
            ("https://github.com/agenticaiuw/hive.git".to_string(), false),
        ]
    );
}
