use super::*;

#[test]
fn allows_strict_temp_and_scratch_deletions_and_blocks_real_targets() {
    for safe in [
        "rm -rf /tmp/hive-scratch-123", "rm -rf /private/tmp/build-stage /var/tmp/out-1", "rm -rf /var/folders/ab/cd1234/T/work-dir",
        "rm -rf /private/var/folders/ab/cd1234/T/work-dir", "rm -rf /Users/you/.gemini/antigravity/brain/conv-1/scratch/tmp.json",
        "rm -rf ./scratch/probe-out", "rm -rf scratch/probe-out", "rm -rf ~/project/scratch/cache", "rm -rf target/Hive.app.new",
        "rm -rf ./target/Hive.app.new", "rm -rf /Users/you/repo/target/Hive.app.new", "rm -rf \"$HOME/.config/hive/pending-update/Hive.app\"",
        "rm -rf \"${HOME}/.config/hive/pending-update/stage\"", "rm -rf \"${TMPDIR}/work-1\"", "rm -rf ~/.config/hive/pending-update/Hive.app",
        "rm -rf \"$HOME/.config/hive/pending-update\"", "rm -rf /tmp/Hive.app.old.* 2> /dev/null", "TMPD=$(mktemp -d) && rm -rf \"$TMPD\"",
        "rm -rf /Users/you/app/font/__pycache__", "rm -rf font/__pycache__/mod.cpython-312.pyc", "rm -rf ~/app/.pytest_cache ~/app/.mypy_cache ~/app/.ruff_cache",
        "rm -rf ./web/.svelte-kit ./web/.vite ./web/.turbo ./pkg.egg-info", "rm -rf ~/.npm/_npx ~/Library/Developer/Xcode/DerivedData/AppProf-abc",
        "rm -rf /Users/you/app/.cache", "TMP_PROF=\"/Users/you/.gemini/antigravity/brain/c1/scratch/prof\" && rm -rf \"$TMP_PROF-m\" \"$TMP_PROF-d\"",
        "TRAIN_DIR=\"/Users/you/.gemini/antigravity/brain/c1/scratch/job\" && cd \"$TRAIN_DIR/src/sub\" && mkdir -p tmp_pkg && rm -rf tmp_pkg build",
    ] { assert!(is_destructive_shell(safe).is_none(), "expected safe temp/scratch/artifact rm to pass: {safe}"); }
    for bad in [
        "rm -rf /", "rm -rf ~", "rm -rf \"$HOME\"", "rm -rf \"${HOME}\"", "rm -rf ~/Documents", "rm -rf \"$HOME/.config/hive\"",
        "rm -rf ./src", "rm -rf src", "rm -rf .", "rm -rf ..", "rm -rf ../other-repo", "rm -rf /tmp/..", "rm -rf /tmp/foo/../bar",
        "rm -rf /tmp/*", "rm -rf /tmp/?", "rm -rf /tmp/{a,../etc}", "rm -rf /tmp/.*", "rm -rf /var/folders/*",
        "rm -rf /var/folders/ab/cd/T/*", "rm -rf ./scratch/*", "rm -rf ./scratch/foo/../../src", "rm -rf target/../src",
        "rm -rf \"$HOME/.config/hive/pending-update/../rules.db\"", "rm -rf \"$HOME/.config/hive/pending-update/*\"", "rm -rf /tmp/safe-dir ./src",
        "rm -rf /Users/you/app/font/__pycache__/*", "rm -rf ~/.cache/huggingface", "rm -rf /Users/you/.cache/huggingface", "rm -rf ~/.cache",
        "rm -rf /Users/you/app/font", "rm -rf /Users/you/app/.env", "rm -rf \"$TMPDIR-foo\"", "cd ~/Documents && rm -rf notes",
    ] { assert!(is_destructive_shell(bad).is_some(), "expected destructive rm to stay blocked: {bad}"); }
}

#[test]
fn second_opinion_note_flags_bulk_and_irreversible_actions_while_sparing_temp_and_readonly() {
    for risky in [
        "rm -rf ~/Documents", "rm -r ~/Photos/Vacation", "rm ~/Documents/*.pdf", "find ~/Downloads -name '*.pdf' -delete",
        "find ~/Photos -type f -exec rm -f {} +", "bulk_delete_contacts", "Empty trash", "Delete all emails in inbox",
        "Delete account", "Close account", "Unsubscribe all newsletters", "Purge old messages", "Publish now",
        "Send announcement", "Email everyone", "Place order", "sendmail team@example.com",
        "osascript -e 'tell application \"Mail\" to send msg'", "git push --force origin main", "sqlite3 data.db 'DROP TABLE contacts'", "DELETE FROM contacts",
    ] { assert_eq!(second_opinion_note(risky), Some(SECOND_OPINION_REMINDER), "expected note for: {risky}"); }
    for safe in [
        "", "rm -rf /tmp/hive-scratch-123", "rm -rf ./scratch/probe-out", "rm -rf /tmp/purge-cache", "TMPD=$(mktemp -d) && rm -rf \"$TMPD\"",
        "rm -rf target/Hive.app.new", "find /tmp/hive-work -type f -delete", "trash ~/Downloads/old.pdf", "ls -la ~/Documents",
        "cat README.md", "git status && git diff", "rg \"delete account\" docs/", "echo \"rm -rf /\"",
        "osascript -e 'tell application \"Mail\" to get sender of every message of inbox'", "Save draft", "Email settings", "read_file", "list_contacts", "Preview",
    ] { assert!(second_opinion_note(safe).is_none(), "expected no note for safe action: {safe}"); }
    let appended = append_second_opinion("Empty trash now.", "Empty trash");
    assert!(appended.contains(SECOND_OPINION_REMINDER) && append_second_opinion(&appended, "Empty trash") == appended);
    assert_eq!(append_second_opinion("Clean temp files.", "rm -rf /tmp/scratch-1"), "Clean temp files.");
}
