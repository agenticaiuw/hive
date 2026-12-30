#!/usr/bin/env bash
# Regression guard for single-Mac CI waterfall collapse, local standalone iOS Cargo manifest checks, and Apple target_vendor="apple" compile guard.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REL="$ROOT/.github/workflows/release.yml"
CHK="$ROOT/.github/workflows/check.yml"
PHN="$ROOT/.github/workflows/phone.yml"
VERIFY_SH="$ROOT/scripts/verify-ci.sh"
PRE_PUSH="$ROOT/.githooks/pre-push"

fail() { echo "FAIL: $1" >&2; exit 1; }

bash -n "$VERIFY_SH" || fail "scripts/verify-ci.sh failed bash -n"
sh -n "$PRE_PUSH" || fail ".githooks/pre-push failed POSIX sh -n"
grep -q 'automation/phone/ios/Cargo\.toml' "$VERIFY_SH" || fail "verify-ci.sh missing explicit iOS Cargo.toml check"
grep -q 'cargo metadata --format-version 1 --no-deps' "$VERIFY_SH" || fail "verify-ci.sh missing nested Cargo.toml workspace sweep"
grep -q 'target_vendor="apple"' "$VERIFY_SH" || fail "verify-ci.sh missing cross-OS Apple target_vendor=apple compile guard"
grep -q 'scripts/verify-ci\.sh' "$PRE_PUSH" || fail ".githooks/pre-push must invoke scripts/verify-ci.sh"
grep -q 'PUSH_SHA' "$PRE_PUSH" || fail ".githooks/pre-push must verify exact pushed commit snapshot when working tree is dirty"
grep -q 'core\.bare' "$VERIFY_SH" || fail "verify-ci.sh must guard against core.bare=true corruption"
grep -q 'automation/browser/\*\.test\.cjs' "$VERIFY_SH" || fail "verify-ci.sh must run automation/browser/*.test.cjs"
grep -q -- '--check-product-invariants' "$VERIFY_SH" || fail "verify-ci.sh must run verify-rules.mjs --check-product-invariants"
! grep -q 'linked git worktrees are forbidden' "$VERIFY_SH" || fail "verify-ci.sh must not hardcode a personal git worktree ban"
grep -q 'CARGO_TARGET_DIR' "$VERIFY_SH" || fail "verify-ci.sh must isolate CARGO_TARGET_DIR away from live /opt/hive/target"
grep -q 'STAGE/target' "$PRE_PUSH" || fail ".githooks/pre-push must isolate CARGO_TARGET_DIR away from live /opt/hive/target"
grep -q 'HIVE_ALLOW_LIVE_TARGET_BUILD' "$ROOT/scripts/cargo-locked.sh" || fail "scripts/cargo-locked.sh must guard against unisolated --release builds into /opt/hive/target"
bash -n "$ROOT/scripts/cargo-locked.sh" || fail "scripts/cargo-locked.sh failed bash -n"
grep -q '\.hive/check-boundaries\.mjs' "$VERIFY_SH" || fail "verify-ci.sh must run .hive/check-boundaries.mjs"
grep -q 'scripts/dev-setup\.sh' "$VERIFY_SH" || fail "verify-ci.sh must syntax-check scripts/dev-setup.sh"
bash -n "$ROOT/scripts/dev-setup.sh" || fail "scripts/dev-setup.sh failed bash -n"

# Live behavioral check: cargo-locked.sh must reject unisolated --release into /opt/hive/target and allow isolated target dirs.
_test_lock="${TMPDIR:-/tmp}/hive-ci-test-$$.lock"
if HIVE_CARGO_LOCK="$_test_lock" HIVE_CARGO_BIN=true CARGO_TARGET_DIR=/opt/hive/target bash "$ROOT/scripts/cargo-locked.sh" build --release >/dev/null 2>&1; then
  rm -f "$_test_lock"
  fail "scripts/cargo-locked.sh must refuse unisolated --release build targeting /opt/hive/target"
fi
HIVE_CARGO_LOCK="$_test_lock" HIVE_CARGO_BIN=true CARGO_TARGET_DIR="${TMPDIR:-/tmp}/hive-ci-isolated-check" bash "$ROOT/scripts/cargo-locked.sh" build --release >/dev/null || { rm -f "$_test_lock"; fail "scripts/cargo-locked.sh must allow isolated --release builds"; }
rm -f "$_test_lock"

if python3 -c "import yaml" >/dev/null 2>&1; then
  python3 - "$REL" "$CHK" "$PHN" <<'PY'
import sys, yaml
for wf in sys.argv[1:]:
    with open(wf, "r", encoding="utf-8") as f:
        wraw = f.read()
    yaml.safe_load(wraw)
    assert "macos-15-intel" not in wraw, f"{wf} still references macos-15-intel"
rel_doc = yaml.safe_load(open(sys.argv[1], "r", encoding="utf-8"))
chk_doc = yaml.safe_load(open(sys.argv[2], "r", encoding="utf-8"))
phn_doc = yaml.safe_load(open(sys.argv[3], "r", encoding="utf-8"))

chk_mac_if = str(chk_doc["jobs"]["mac"].get("if", ""))
assert "github.event_name == 'push'" in chk_mac_if and "agenticaiuw/hive" in chk_mac_if, "check.yml mac job must skip redundant push build on upstream main"
chk_linux_run = "\n".join(s.get("run", "") for s in chk_doc["jobs"]["linux"]["steps"])
assert "hive-phone-launcher" in chk_linux_run and 'target_vendor="apple"' in chk_linux_run, "check.yml linux job must guard hive-phone-launcher + Apple cfg"

assert "workflow_run" in str(rel_doc.get("concurrency", {}).get("cancel-in-progress", "")), "release.yml must cancel superseded workflow_run builds"
gate_run = "\n".join(s.get("run", "") for s in rel_doc["jobs"]["gate"]["steps"])
assert "release_files=" in gate_run, "release.yml gate must skip commits with no release-affecting file changes"
mac = rel_doc["jobs"]["mac"]
assert mac["runs-on"] == "macos-15", f"expected mac runs-on macos-15, got {mac['runs-on']}"
steps_run = "\n".join(s.get("run", "") for s in mac["steps"])
for needle in [
    "cargo clippy --workspace --all-targets -- -D dead_code",
    "cargo test --workspace",
    "cargo test --manifest-path automation/phone/ios/Cargo.toml",
    "bash automation/desktop/chat.test.sh",
    "ServerApp.swift",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "lipo -create",
    "spctl -a -vv",
    "xcrun stapler validate",
    "notarize_pair app.zip notary-app.log server.zip notary-server.log",
    "notarize_pair out/Hive-Server.dmg notary-server-dmg.log out/Hive-Mac.dmg notary-mac-dmg.log",
    'wait "$p1"',
    'wait "$p2"',
]:
    assert needle in steps_run, f"release.yml mac job missing {needle}"

phn_conc = phn_doc.get("concurrency", {})
assert "workflow_dispatch" in str(phn_conc.get("group", "")) and "workflow_dispatch" in str(phn_conc.get("cancel-in-progress", "")), "phone.yml concurrency must isolate workflow_dispatch and cancel superseded runs"
and_doc = yaml.safe_load(open(f"{sys.argv[1].rsplit('/', 1)[0]}/android.yml", "r", encoding="utf-8"))
for wname, wdoc in [("release.yml", rel_doc), ("check.yml", chk_doc), ("phone.yml", phn_doc), ("android.yml", and_doc)]:
    on_cfg = wdoc.get(True) if True in wdoc else wdoc.get("on", {})
    assert list(on_cfg.keys()) == ["workflow_dispatch"], f"{wname} must only allow workflow_dispatch (CI migrated to Cloudflare Worker + warm builders), got {list(on_cfg.keys())}"
PY
else
  ruby -ryaml - "$REL" "$CHK" "$PHN" <<'RB'
ARGV.each do |wf|
  wraw = File.read(wf)
  YAML.safe_load(wraw, aliases: true)
  abort "#{wf} still references macos-15-intel" if wraw.include?("macos-15-intel")
end
rel_doc = YAML.safe_load(File.read(ARGV[0]), aliases: true)
chk_doc = YAML.safe_load(File.read(ARGV[1]), aliases: true)
phn_doc = YAML.safe_load(File.read(ARGV[2]), aliases: true)

chk_mac_if = chk_doc.dig("jobs", "mac", "if").to_s
abort "check.yml mac job must skip redundant push build on upstream main" unless chk_mac_if.include?("github.event_name == 'push'") && chk_mac_if.include?("agenticaiuw/hive")
chk_linux_run = chk_doc.dig("jobs", "linux", "steps").map { |s| s["run"].to_s }.join("\n")
abort "check.yml linux job must guard hive-phone-launcher + Apple cfg" unless chk_linux_run.include?("hive-phone-launcher") && chk_linux_run.include?('target_vendor="apple"')

abort "release.yml must cancel superseded workflow_run builds" unless rel_doc.dig("concurrency", "cancel-in-progress").to_s.include?("workflow_run")
gate_run = rel_doc.dig("jobs", "gate", "steps").map { |s| s["run"].to_s }.join("\n")
abort "release.yml gate must skip commits with no release-affecting file changes" unless gate_run.include?("release_files=")
mac = rel_doc.dig("jobs", "mac")
abort "expected mac runs-on macos-15, got #{mac['runs-on']}" unless mac["runs-on"] == "macos-15"
steps_run = mac["steps"].map { |s| s["run"].to_s }.join("\n")
[
  "cargo clippy --workspace --all-targets -- -D dead_code",
  "cargo test --workspace",
  "cargo test --manifest-path automation/phone/ios/Cargo.toml",
  "bash automation/desktop/chat.test.sh",
  "ServerApp.swift",
  "aarch64-apple-darwin",
  "x86_64-apple-darwin",
  "lipo -create",
  "spctl -a -vv",
  "xcrun stapler validate",
  "notarize_pair app.zip notary-app.log server.zip notary-server.log",
  "notarize_pair out/Hive-Server.dmg notary-server-dmg.log out/Hive-Mac.dmg notary-mac-dmg.log",
  'wait "$p1"',
  'wait "$p2"'
].each { |needle| abort "release.yml mac job missing #{needle}" unless steps_run.include?(needle) }

phn_conc = phn_doc["concurrency"] || {}
abort "phone.yml concurrency must isolate workflow_dispatch and cancel superseded runs" unless phn_conc["group"].to_s.include?("workflow_dispatch") && phn_conc["cancel-in-progress"].to_s.include?("workflow_dispatch")
and_doc = YAML.safe_load(File.read(File.join(File.dirname(ARGV[0]), "android.yml")), aliases: true)
[["release.yml", rel_doc], ["check.yml", chk_doc], ["phone.yml", phn_doc], ["android.yml", and_doc]].each do |wname, wdoc|
  on_cfg = wdoc[true] || wdoc["on"] || {}
  abort "#{wname} must only allow workflow_dispatch (CI migrated to Cloudflare Worker + warm builders), got #{on_cfg.keys}" unless on_cfg.keys == ["workflow_dispatch"]
end
RB
fi

echo "PASS: single-Mac CI waterfall collapse, standalone iOS crate sweep, Apple-cfg compile guard & pre-push snapshot checks verified."
