//! Deterministic hardcoded secret token & US SSN guard (zero external regex crates).
use super::verifiers::{git_added_lines, VerifierViolation};
use std::{collections::HashSet, path::Path, process::Command};

const EXEMPT_TAG: &str = "@rule-exempt:secret-guard";

/// True when `path` is a deliberate test fixture or mock data path excluded from secret scanning.
pub fn is_test_fixture_path(path: &str) -> bool {
    let norm = path.trim().replace('\\', "/").to_ascii_lowercase();
    if norm.is_empty() { return false; }
    let segs: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    if segs.iter().any(|s| matches!(*s, "fixtures" | "fixture" | "__fixtures__" | "testdata" | "mocks" | "__mocks__")) { return true; }
    let base = *segs.last().unwrap_or(&"");
    [".fixture.", "_fixture.", "fixture_", "fixtures.", ".mock.", "_mock.", "mock_"].iter().any(|k| base.contains(k))
}

fn is_placeholder_tail(tail: &str) -> bool {
    let low = tail.to_ascii_lowercase();
    if ["example", "placeholder", "your_key", "your-key", "your_token", "your-token", "redacted", "changeme", "replace_me", "dummy", "fake_key", "fake-key"].iter().any(|k| low.contains(k)) { return true; }
    if tail.len() >= 8 {
        let (mut uniq, mut count) = ([false; 128], 0usize);
        for &b in tail.as_bytes() {
            let i = (b as usize).min(127);
            if !uniq[i] { uniq[i] = true; count += 1; if count > 2 { return false; } }
        }
        return true;
    }
    false
}

fn find_key(line: &str, pfx: &str, min_tail: usize, exact: Option<usize>, pred: fn(u8) -> bool) -> bool {
    let (b, mut off) = (line.as_bytes(), 0usize);
    while let Some(rel) = line[off..].find(pfx) {
        let s = off + rel;
        if s == 0 || (!b[s - 1].is_ascii_alphanumeric() && b[s - 1] != b'_' && b[s - 1] != b'-') {
            let ts = s + pfx.len();
            let mut te = ts;
            while te < b.len() && pred(b[te]) { te += 1; }
            let len_ok = exact.map_or(te - ts >= min_tail, |n| te - ts == n);
            if len_ok && (te == b.len() || (!b[te].is_ascii_alphanumeric() && b[te] != b'_')) && !is_placeholder_tail(&line[ts..te]) { return true; }
        }
        off = s + 1;
    }
    false
}

fn is_ssn_adj(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') }

/// Detects valid-area US SSNs (`\b(?!000|666|9\d\d)\d{3}-(?!00)\d{2}-(?!0000)\d{4}\b`),
/// excluding the canonical sequential placeholder (`123`/`45`/`6789`) and hex/UUID hyphen chains.
fn has_valid_us_ssn(line: &str) -> bool {
    let b = line.as_bytes();
    if b.len() < 11 { return false; }
    for i in 0..=b.len() - 11 {
        if b[i + 3] != b'-' || b[i + 6] != b'-' || !b[i..i + 3].iter().all(u8::is_ascii_digit) || !b[i + 4..i + 6].iter().all(u8::is_ascii_digit) || !b[i + 7..i + 11].iter().all(u8::is_ascii_digit) { continue; }
        if (i > 0 && is_ssn_adj(b[i - 1])) || (i + 11 < b.len() && is_ssn_adj(b[i + 11])) { continue; }
        let (area, group, serial) = (&line[i..i + 3], &line[i + 4..i + 6], &line[i + 7..i + 11]);
        if area == "000" || area == "666" || b[i] == b'9' || group == "00" || serial == "0000" || &line[i..i + 11] == concat!("123", "-", "45", "-", "6789") { continue; }
        return true;
    }
    false
}

fn is_key_ch(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') }
fn is_gh_ch(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }
fn is_aws_ch(b: u8) -> bool { b.is_ascii_uppercase() || b.is_ascii_digit() }
fn is_slack_ch(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'-' }

/// Scans a single line for hardcoded API keys or valid-area US SSNs (never returns raw secret text).
pub fn scan_line_for_secret(line: &str) -> Option<&'static str> {
    if line.is_empty() || line.contains(EXEMPT_TAG) { return None; }
    if find_key(line, "sk-ant-api03-", 20, None, is_key_ch) { return Some("Anthropic API key"); }
    if find_key(line, "sk-proj-", 20, None, is_key_ch) { return Some("OpenAI project API key"); }
    if ["ghp_", "gho_", "ghu_", "ghs_"].iter().any(|p| find_key(line, p, 20, None, is_gh_ch)) { return Some("GitHub access token"); }
    if find_key(line, "AKIA", 16, Some(16), is_aws_ch) { return Some("AWS access key ID"); }
    if ["xoxb-", "xoxp-"].iter().any(|p| find_key(line, p, 16, None, is_slack_ch)) { return Some("Slack token"); }
    if find_key(line, "AIza", 30, None, is_key_ch) { return Some("Google API key"); }
    has_valid_us_ssn(line).then_some("US SSN")
}

fn make_violation(file: &str, line: usize, kind: &'static str) -> VerifierViolation {
    VerifierViolation { rule_id: "secret-guard".into(), file: file.into(), line, message: format!("Potential hardcoded {kind} detected — remove secret and load from env/vault (use `{EXEMPT_TAG}` only for intentional test data).") }
}

/// Scans full file text for hardcoded API keys or US SSNs.
pub fn check_text_for_secrets(rel_path: &str, text: &str) -> Vec<VerifierViolation> {
    if text.is_empty() || is_test_fixture_path(rel_path) { return vec![]; }
    let mut out = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if let Some(kind) = scan_line_for_secret(line) { out.push(make_violation(rel_path, idx + 1, kind)); if out.len() >= 8 { break; } }
    }
    out
}

/// Scans git-diff added lines and untracked files (optionally scoped) for hardcoded API keys or US SSNs.
pub fn check_diff_for_secrets(repo_dir: &Path, base_ref: &str, scoped: &[String]) -> Vec<VerifierViolation> {
    if !repo_dir.is_dir() { return vec![]; }
    let dir_s = repo_dir.to_string_lossy();
    let scope_set = (!scoped.is_empty()).then(|| {
        let (nf, cf) = (hive_protocol::normalize_rel_path(&dir_s), hive_protocol::normalize_rel_path(&hive_protocol::canonical_folder(&dir_s)));
        scoped.iter().map(|p| super::bloat::norm_scope_rel(&nf, &cf, p)).filter(|p| !p.is_empty()).collect::<HashSet<_>>()
    });
    let in_scope = |rel: &str| scope_set.as_ref().is_none_or(|s| s.contains(&hive_protocol::normalize_rel_path(rel)));
    let eff_ref = if base_ref.trim().is_empty() { "HEAD" } else { base_ref };
    let mut out = Vec::new();
    for (f, ln, txt) in git_added_lines(repo_dir, eff_ref) {
        if !in_scope(&f) || super::bloat::is_skipped_rel(&f) || is_test_fixture_path(&f) { continue; }
        if let Some(kind) = scan_line_for_secret(&txt) { out.push(make_violation(&f, ln, kind)); if out.len() >= 8 { return out; } }
    }
    if let Some(o) = Command::new("git").args(["-C", &dir_s, "ls-files", "--others", "--exclude-standard"]).output().ok().filter(|o| o.status.success()) {
        for rel in String::from_utf8_lossy(&o.stdout).lines() {
            if !in_scope(rel) || super::bloat::is_skipped_rel(rel) || is_test_fixture_path(rel) { continue; }
            if let Some(body) = super::bloat::read_text_file(&repo_dir.join(rel)) {
                for v in check_text_for_secrets(rel, &body) { out.push(v); if out.len() >= 8 { return out; } }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_api_keys_and_valid_ssns_while_excluding_placeholders_uuids_fixtures_and_exemptions() {
        for (line, exp) in [
            (concat!("k=\"sk-ant-", "api03-AbCdEfGhIjKlMnOpQrStUvWx1234\""), "Anthropic"), (concat!("k=\"sk-", "proj-AbCdEfGhIjKlMnOpQrStUvWx1234\""), "OpenAI"),
            (concat!("T=", "ghp_", "AbCdEfGhIjKlMnOpQrStUvWx1234567890"), "GitHub"), (concat!("T=", "gho_", "AbCdEfGhIjKlMnOpQrStUvWx1234567890"), "GitHub"),
            (concat!("T=", "ghu_", "AbCdEfGhIjKlMnOpQrStUvWx1234567890"), "GitHub"), (concat!("T=", "ghs_", "AbCdEfGhIjKlMnOpQrStUvWx1234567890"), "GitHub"),
            (concat!("A=", "AKIA", "Z9K2M4N6P8Q1R3S5"), "AWS"), (concat!("S=", "xoxb-", "1234567890-1234567890-AbCdEfGh"), "Slack"),
            (concat!("S=", "xoxp-", "1234567890-1234567890-AbCdEfGh"), "Slack"), (concat!("G=", "AIza", "SyAbCdEfGhIjKlMnOpQrStUvWxYz0123456"), "Google"),
            (concat!("ssn=\"", "234", "-", "56", "-", "7890", "\""), "US SSN"),
        ] {
            assert!(scan_line_for_secret(line).is_some_and(|h| h.contains(exp)), "missed {exp} in {line}");
            assert!(scan_line_for_secret(&format!("{line} // {EXEMPT_TAG}")).is_none());
        }
        for safe in [concat!("123", "-", "45", "-", "6789"), "000-12-3456", "666-12-3456", "901-12-3456", "234-00-7890", "234-56-0000", "550e8400-e29b-41d4-a716-446655440000", concat!("dead-", "234", "-", "56", "-", "7890"), concat!("234", "-", "56", "-", "7890", "-beef"), concat!("0x", "234", "-", "56", "-", "7890"), concat!("AKIA", "IOSFODNN7EXAMPLE"), concat!("sk-ant-", "api03-xxxxxxxxxxxxxxxxxxxxxxxxxxxx")] {
            assert!(scan_line_for_secret(safe).is_none(), "false positive on {safe}");
        }
        let synth_ssn = concat!("234", "-", "56", "-", "7890");
        assert!(check_text_for_secrets("src/user.rs", &format!("let s = \"{synth_ssn}\";\n")).len() == 1 && check_text_for_secrets("tests/fixtures/users.json", &format!("{synth_ssn}\n")).is_empty() && check_text_for_secrets("src/a.fixture.ts", &format!("{synth_ssn}\n")).is_empty());
    }
}
