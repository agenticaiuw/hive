#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$ROOT/automation/desktop/package.sh"
SYNC="$ROOT/automation/desktop/mac/RuntimeSync.swift"
REL="$ROOT/.github/workflows/release.yml"

pass=0
ok() { pass=$((pass + 1)); echo "PASS: $1"; }
fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. POSIX sh syntax check on package.sh
sh -n "$PKG" || fail "package.sh failed POSIX sh -n"
ok "package.sh passes sh -n"

# 2. package.sh mac-fast, incremental reuse, HiveLocalFast, and mac-install verification
grep -q '"\$1" = "mac-fast"' "$PKG" || fail "package.sh missing mac-fast subcommand"
[ "$(grep -c '"\$1" = "mac-fast"' "$PKG")" = "1" ] || fail "package.sh should check \$1 = mac-fast exactly once (use fast_mode after shift)"
grep -q -- '--notarize' "$PKG" || fail "package.sh missing --notarize flag"
grep -q -- '--install' "$PKG" || fail "package.sh missing --install flag"
grep -q -- '--no-stage' "$PKG" || fail "package.sh missing --no-stage flag"
grep -q 'target/Hive.app' "$PKG" || fail "package.sh missing default target/Hive.app output"
grep -q 'pending-update' "$PKG" || fail "package.sh missing pending-update staging"
grep -q 'ditto --noqtn' "$PKG" || fail "package.sh missing ditto --noqtn staging"
grep -q 'plist_get "\$inst_plist" HiveGitSha' "$PKG" || fail "package.sh missing HiveGitSha read"
grep -q 'cargo build --release -p hive -p hive-server' "$PKG" || fail "package.sh missing incremental cargo build fallback"
for p in 'automation/desktop/*.rs' 'automation/desktop/harness' 'cloud' 'Cargo.toml' 'Cargo.lock'; do
  grep -Fq "$p" "$PKG" || fail "package.sh missing Rust change path $p"
done
for p in 'automation/browser' 'product-design/web/chat.js'; do
  grep -Fq "$p" "$PKG" || fail "package.sh missing Safari change path $p"
done
grep -q 'swiftc -O -parse-as-library -target "\$host_arch-apple-macos14"' "$PKG" || fail "package.sh missing native-arch HiveIDE swiftc build"
grep -q '<key>HiveLocalFast</key><true/>' "$PKG" || fail "package.sh missing HiveLocalFast plist flag"
grep -q 'com.apple.quarantine' "$PKG" || fail "package.sh missing quarantine strip"
grep -q 'elapsed=' "$PKG" || fail "package.sh missing elapsed timing output"
grep -q 'is_trusted_local_fast_bundle' "$PKG" || fail "package.sh mac-install missing local-fast verification helper"
grep -q 'codesign --verify --deep --strict' "$PKG" || fail "package.sh mac-install missing strict deep codesign verify"
grep -q 'app.hive.mac' "$PKG" || fail "package.sh mac-install missing bundle ID check"
grep -q 'HIVE_ALLOW_UNNOTARIZED:-0' "$PKG" || fail "package.sh mac-install lost HIVE_ALLOW_UNNOTARIZED guard"
grep -q 'replaceItemAt' "$PKG" || fail "package.sh mac-install lost atomic replaceItemAt"
grep -q 'pluginkit' "$PKG" || fail "package.sh mac-install lost pluginkit registration"
grep -q 'lsreg' "$PKG" || fail "package.sh mac-install lost lsregister"
ok "package.sh defines mac-fast, incremental reuse, HiveLocalFast, and safe mac-install"

# 2b. Behavioral check on mac-install trust gate using stubbed macOS tools
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
STUB="$TMP/bin"
mkdir -p "$STUB" "$TMP/fake.app/Contents" "$TMP/pkg_root/automation/desktop"
cp "$PKG" "$TMP/pkg_root/automation/desktop/package.sh"
cat > "$STUB/spctl" <<'EOF'
#!/bin/sh
exit 1
EOF
cat > "$STUB/codesign" <<'EOF'
#!/bin/sh
if [ "$1" = "--verify" ]; then
  [ "${STUB_CODESIGN_OK:-1}" = "1" ] && exit 0 || exit 1
fi
if [ "$1" = "-dv" ]; then
  echo "TeamIdentifier=${STUB_SRC_TEAM:-TEAM123456}" >&2
  exit 0
fi
exit 0
EOF
cat > "$STUB/pgrep" <<'EOF'
#!/bin/sh
# Return a live PID so mac-install exits cleanly (code 2) right after passing the trust gate.
echo 99999
exit 0
EOF
mkdir -p "$TMP/usr_libexec"
cat > "$TMP/usr_libexec/PlistBuddy" <<'EOF'
#!/bin/sh
case "$2" in
  "Print :HiveLocalFast") echo "${STUB_LOCAL_FAST:-false}" ;;
  "Print :CFBundleIdentifier") echo "${STUB_BUNDLE_ID:-app.hive.mac}" ;;
  *) echo "" ;;
esac
EOF
chmod +x "$STUB/spctl" "$STUB/codesign" "$STUB/pgrep" "$TMP/usr_libexec/PlistBuddy"
sed "s|/usr/libexec/PlistBuddy|$TMP/usr_libexec/PlistBuddy|g" "$PKG" > "$TMP/pkg_root/automation/desktop/package.sh"

# Case A: unnotarized non-local-fast bundle must be refused (exit 1)
if PATH="$STUB:$PATH" STUB_LOCAL_FAST=false sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed unnotarized non-local-fast bundle"
fi
# Case B: HiveLocalFast=true but wrong bundle ID must be refused (exit 1)
if PATH="$STUB:$PATH" STUB_LOCAL_FAST=true STUB_BUNDLE_ID=com.evil.app sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed HiveLocalFast bundle with wrong bundle ID"
fi
# Case C: HiveLocalFast=true but failing codesign must be refused (exit 1)
if PATH="$STUB:$PATH" STUB_LOCAL_FAST=true STUB_BUNDLE_ID=app.hive.mac STUB_CODESIGN_OK=0 sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed HiveLocalFast bundle failing codesign"
fi
# Case D: valid HiveLocalFast bundle passes trust gate (hits open-app exit 2)
set +e
PATH="$STUB:$PATH" STUB_LOCAL_FAST=true STUB_BUNDLE_ID=app.hive.mac STUB_CODESIGN_OK=1 sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1
rc=$?
set -e
[ "$rc" = "2" ] || fail "expected valid HiveLocalFast bundle to pass trust gate (exit 2), got exit $rc"
ok "mac-install trust gate behavioral tests pass"

# 3. RuntimeSync.swift checks
lines=$(wc -l < "$SYNC" | tr -d ' ')
[ "$lines" -lt 1000 ] || fail "RuntimeSync.swift exceeded 1000 LOC ($lines)"
! grep -q 'JSONSerialization\.data(withJSONObject:' "$SYNC" || fail "RuntimeSync.swift contains raw JSONSerialization.data"
grep -q 'func isTrustedLocalFastBundle(at path: String) -> Bool' "$SYNC" || fail "RuntimeSync.swift missing isTrustedLocalFastBundle"
grep -q 'HiveLocalFast' "$SYNC" || fail "RuntimeSync.swift missing HiveLocalFast check"
grep -q 'app\.hive\.mac' "$SYNC" || fail "RuntimeSync.swift missing app.hive.mac check"
grep -q '"--verify", "--deep", "--strict"' "$SYNC" || fail "RuntimeSync.swift missing strict deep codesign verify"
grep -q 'teamIdentifier(at:' "$SYNC" || fail "RuntimeSync.swift missing TeamIdentifier check"
grep -q 'func isAllowedLocalFastPath(' "$SYNC" || fail "RuntimeSync.swift missing isAllowedLocalFastPath"
grep -q 'func stageNotarizedApp(.*allowLocalFast: Bool = false)' "$SYNC" || fail "RuntimeSync.swift stageNotarizedApp must default allowLocalFast=false"
grep -q 'func standaloneInstallScript(reopen: Bool, allowLocalFast: Bool = false)' "$SYNC" || fail "RuntimeSync.swift standaloneInstallScript must default allowLocalFast=false"
grep -q 'func buildLocalFastMacUpdate()' "$SYNC" || fail "RuntimeSync.swift missing buildLocalFastMacUpdate"
grep -q 'func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool)' "$SYNC" || fail "RuntimeSync.swift altered macUpdatePhase signature"
! (grep -n 'unpackedApp' "$SYNC" | grep -q 'allowLocalFast') || fail "remote GitHub download must NEVER enable allowLocalFast"
! (awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC" | grep -qE 'quitCompletely|NSApp\.terminate') || fail "installMacApp must never quit Hive"
! (awk '/func standaloneInstallScript/,/^    \}/' "$SYNC" | grep -v '^[[:space:]]*//' | grep -q "'") || fail "standaloneInstallScript must not contain single quotes (embedded inside sh -c)"
ok "RuntimeSync.swift keeps local-fast trust verified and remote downloads strictly spctl-gated ($lines LOC)"

# 4. .github/workflows/release.yml YAML & CI speedup checks
python3 - "$REL" <<'PY'
import sys, yaml
with open(sys.argv[1], "r", encoding="utf-8") as f:
    raw = f.read()
doc = yaml.safe_load(raw)
assert "macos-15-intel" not in raw, "release.yml still references macos-15-intel"
mac = doc["jobs"]["mac"]
assert mac["runs-on"] == "macos-15", f"expected mac runs-on macos-15, got {mac['runs-on']}"
steps_run = "\n".join(s.get("run", "") for s in mac["steps"])
assert "aarch64-apple-darwin" in steps_run, "missing aarch64-apple-darwin build"
assert "x86_64-apple-darwin" in steps_run, "missing x86_64-apple-darwin build"
assert "lipo -create" in steps_run, "missing lipo universal binary combine"
assert "spctl -a -vv" in steps_run, "missing spctl verification"
assert "xcrun stapler validate" in steps_run, "missing stapler validation"
assert "notarize_pair app.zip notary-app.log server.zip notary-server.log" in steps_run, "zip notarization not parallelized"
assert "notarize_pair out/Hive-Server.dmg notary-server-dmg.log out/Hive-Mac.dmg notary-mac-dmg.log" in steps_run, "dmg notarization not parallelized"
assert 'wait "$p1"' in steps_run and 'wait "$p2"' in steps_run, "missing wait in notarize_pair"
PY
ok "release.yml is valid YAML, uses macos-15, preserves universal builds + spctl, and parallelizes notarization"

echo "ALL $pass CHECKS PASSED"
