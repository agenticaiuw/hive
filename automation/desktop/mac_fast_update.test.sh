#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$ROOT/automation/desktop/package.sh"
SYNC="$ROOT/automation/desktop/mac/RuntimeSync.swift"
IDE="$ROOT/automation/desktop/mac/HiveIDE.swift"
REL="$ROOT/.github/workflows/release.yml"

pass=0
ok() { pass=$((pass + 1)); echo "PASS: $1"; }
fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. POSIX sh syntax check on package.sh
sh -n "$PKG" || fail "package.sh failed POSIX sh -n"
ok "package.sh passes sh -n"

# 2. package.sh mac-fast notarization-by-default, always-rebuild Safari.appex, and safe mac-install verification
grep -q '"\$1" = "mac-fast"' "$PKG" || fail "package.sh missing mac-fast subcommand"
[ "$(grep -c '"\$1" = "mac-fast"' "$PKG")" = "1" ] || fail "package.sh should check \$1 = mac-fast exactly once (use fast_mode after shift)"
grep -q 'do_notarize=1' "$PKG" || fail "package.sh must default do_notarize=1 so Safari never hides Hive.appex"
grep -q -- '--no-notarize' "$PKG" || fail "package.sh missing explicit --no-notarize dev-only flag"
grep -q -- '--notarize' "$PKG" || fail "package.sh missing --notarize flag"
grep -q -- '--install' "$PKG" || fail "package.sh missing --install flag"
grep -q -- '--no-stage' "$PKG" || fail "package.sh missing --no-stage flag"
grep -q 'target/Hive.app' "$PKG" || fail "package.sh missing default target/Hive.app output"
grep -q 'pending-update' "$PKG" || fail "package.sh missing pending-update staging"
grep -q '"\$notarize_status" = "notarized"' "$PKG" || fail "package.sh must refuse staging unnotarized builds to pending-update"
grep -q 'ditto --noqtn' "$PKG" || fail "package.sh missing ditto --noqtn staging"
grep -q 'plist_get "\$inst_plist" HiveGitSha' "$PKG" || fail "package.sh missing HiveGitSha read"
grep -q 'cargo build --release -p hive -p hive-server' "$PKG" || fail "package.sh missing incremental cargo build fallback"
for p in 'automation/desktop/*.rs' 'automation/desktop/harness' 'cloud' 'Cargo.toml' 'Cargo.lock'; do
  grep -Fq "$p" "$PKG" || fail "package.sh missing Rust change path $p"
done
grep -q 'swiftc -O -parse-as-library -target "\$host_arch-apple-macos14"' "$PKG" || fail "package.sh missing native-arch HiveIDE swiftc build"
! grep -q 'HiveLocalFast' "$PKG" || fail "package.sh must NOT write or trust unnotarized HiveLocalFast bundles"
! grep -q 'is_trusted_local_fast_bundle' "$PKG" || fail "package.sh mac-install must NOT bypass spctl for local-fast bundles"
! grep -q 'reuse_safari=1' "$PKG" || fail "package.sh must ALWAYS rebuild Safari.appex cleanly (no reuse_safari=1 skip)"
grep -q 'spctl -a -t exec -vv "\$src"' "$PKG" || fail "package.sh mac-install missing spctl verification"
grep -q 'xcrun stapler validate "\$src"' "$PKG" || fail "package.sh mac-install missing xcrun stapler validate"
grep -q 'HIVE_ALLOW_UNNOTARIZED:-0' "$PKG" || fail "package.sh mac-install lost HIVE_ALLOW_UNNOTARIZED guard"
grep -q 'replaceItemAt' "$PKG" || fail "package.sh mac-install lost atomic replaceItemAt"
grep -q 'pluginkit -e use -i app.hive.mac.safari' "$PKG" || fail "package.sh mac-install missing pluginkit -e use enable"
grep -q 'pluginkit -r' "$PKG" || fail "package.sh mac-install missing stale pluginkit cleanup"
grep -q '\${dest}\.new' "$PKG" || fail "package.sh mac-install missing stale Hive.app.new cleanup"
grep -q 'lsreg' "$PKG" || fail "package.sh mac-install lost lsregister"
ok "package.sh enforces notarization+stapling, always rebuilds Safari.appex, and cleans/enables pluginkit"

# 2b. Behavioral check on mac-install trust gate using stubbed macOS tools
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
STUB="$TMP/bin"
mkdir -p "$STUB" "$TMP/fake.app/Contents" "$TMP/pkg_root/automation/desktop"
cp "$PKG" "$TMP/pkg_root/automation/desktop/package.sh"
cat > "$STUB/spctl" <<'EOF'
#!/bin/sh
[ "${STUB_SPCTL_OK:-0}" = "1" ] && exit 0 || exit 1
EOF
cat > "$STUB/xcrun" <<'EOF'
#!/bin/sh
if [ "$1" = "stapler" ] && [ "$2" = "validate" ]; then
  [ "${STUB_STAPLER_OK:-0}" = "1" ] && exit 0 || exit 1
fi
exit 0
EOF
cat > "$STUB/pgrep" <<'EOF'
#!/bin/sh
# Return a live PID so mac-install exits cleanly (code 2) right after passing the trust gate.
echo 99999
exit 0
EOF
chmod +x "$STUB/spctl" "$STUB/xcrun" "$STUB/pgrep"

# Case A: unnotarized bundle (spctl fails) must be refused (exit 1)
if PATH="$STUB:$PATH" STUB_SPCTL_OK=0 STUB_STAPLER_OK=1 sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed bundle failing spctl"
fi
# Case B: spctl passes but missing stapled ticket must be refused (exit 1)
if PATH="$STUB:$PATH" STUB_SPCTL_OK=1 STUB_STAPLER_OK=0 sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed unstapled bundle"
fi
# Case C: both spctl and stapler validate pass -> hits open-app exit 2
set +e
PATH="$STUB:$PATH" STUB_SPCTL_OK=1 STUB_STAPLER_OK=1 sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1
rc=$?
set -e
[ "$rc" = "2" ] || fail "expected notarized+stapled bundle to pass trust gate (exit 2), got exit $rc"
# Case D: explicit HIVE_ALLOW_UNNOTARIZED=1 override -> hits open-app exit 2
set +e
PATH="$STUB:$PATH" STUB_SPCTL_OK=0 STUB_STAPLER_OK=0 HIVE_ALLOW_UNNOTARIZED=1 sh "$TMP/pkg_root/automation/desktop/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1
rc=$?
set -e
[ "$rc" = "2" ] || fail "expected HIVE_ALLOW_UNNOTARIZED=1 override to pass trust gate (exit 2), got exit $rc"
ok "mac-install trust gate behavioral tests pass"

# 3. RuntimeSync.swift & HiveIDE.swift checks
lines=$(wc -l < "$SYNC" | tr -d ' ')
[ "$lines" -lt 1000 ] || fail "RuntimeSync.swift exceeded 1000 LOC ($lines)"
! grep -q 'JSONSerialization\.data(withJSONObject:' "$SYNC" || fail "RuntimeSync.swift contains raw JSONSerialization.data"
! grep -qE 'HiveLocalFast|isTrustedLocalFastBundle|isAllowedLocalFastPath|allowLocalFast' "$SYNC" || fail "RuntimeSync.swift must NOT contain unnotarized local-fast bypasses"
grep -q 'func isNotarizedAndStapled(at path: String) -> Bool' "$SYNC" || fail "RuntimeSync.swift missing isNotarizedAndStapled"
grep -q '"stapler", "validate"' "$SYNC" || fail "RuntimeSync.swift missing xcrun stapler validate check"
grep -q 'func stageNotarizedApp(from source: String, to pending: String, minExeDate: Date, unnotarizedError: String)' "$SYNC" || fail "RuntimeSync.swift altered stageNotarizedApp signature"
grep -q 'func standaloneInstallScript(reopen: Bool)' "$SYNC" || fail "RuntimeSync.swift altered standaloneInstallScript signature"
grep -q 'pluginkit -e use -i app.hive.mac.safari' "$SYNC" || fail "RuntimeSync.swift standaloneInstallScript missing pluginkit -e use"
grep -q 'Hive.app.new' "$SYNC" || fail "RuntimeSync.swift standaloneInstallScript missing stale Hive.app.new cleanup"
grep -q '"automation/browser", "automation/desktop/package.sh"' "$SYNC" || fail "RuntimeSync.swift missing Safari/package.sh dirty check"
grep -q 'HiveInstance.registerSafariExtension()' "$SYNC" || fail "RuntimeSync.swift didWakeNotification missing registerSafariExtension"
grep -q 'func buildLocalFastMacUpdate()' "$SYNC" || fail "RuntimeSync.swift missing buildLocalFastMacUpdate"
grep -q 'func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool)' "$SYNC" || fail "RuntimeSync.swift altered macUpdatePhase signature"
grep -q 'newerSourceAvailable ? \.available : ((staleOnDisk || stagedPending) ? \.readyToRestart : \.upToDate)' "$SYNC" || fail "RuntimeSync.swift macUpdatePhase must prioritize newerSourceAvailable over staleOnDisk/stagedPending"
grep -q 'func effectiveReadySha(runningSha: String?, diskSha: String?, pendingSha: String?, staleOnDisk: Bool, stagedPending: Bool)' "$SYNC" || fail "RuntimeSync.swift missing effectiveReadySha"
grep -q 'func selectNewestInstallSource(' "$SYNC" || fail "RuntimeSync.swift missing selectNewestInstallSource"
grep -q 'func fallbackRemoteReleaseSha(' "$SYNC" || fail "RuntimeSync.swift missing fallbackRemoteReleaseSha"
grep -q 'func extractBuildErrorLine(' "$SYNC" || fail "RuntimeSync.swift missing extractBuildErrorLine"
grep -q 'last-update-build\.log' "$SYNC" || fail "RuntimeSync.swift missing last-update-build.log capture"
grep -q 'lastInstallError' "$SYNC" || fail "RuntimeSync.swift missing persistent lastInstallError state"
grep -q 'FileManager.default.fileExists(atPath: repoDir) ? repoDir : home' "$SYNC" || fail "RuntimeSync.swift runLocalFastBuild must run from repoDir"
grep -q 'isUpdateFailureDetail(s\.macUpdateDetail)' "$ROOT/automation/desktop/mac/CalmRailV5.swift" || fail "CalmRailV5.swift missing update failure visual cue"
grep -q '\.help(s\.macUpdateDetail' "$ROOT/automation/desktop/mac/CalmRailV5.swift" || fail "CalmRailV5.swift missing .help(s.macUpdateDetail) on sidebar update button"
grep -q 'fetchLatestRemoteReleaseSha' "$SYNC" || fail "RuntimeSync.swift missing uncached fetchLatestRemoteReleaseSha"
! (awk '/func isRemoteReleaseNewer\(/,/^    \}/' "$SYNC" | grep -qE 'guard !staleOnDisk|guard .*!stagedPending|!newerLocalSource') || fail "isRemoteReleaseNewer must not bail out when staleOnDisk, stagedPending, or newerLocalSource is true"
! (awk '/func refreshMacUpdateAvailability\(/,/^    \}/' "$SYNC" | grep -q 'if local\.stale || local\.stagedPending') || fail "refreshMacUpdateAvailability must still check remote releases when stale/staged"
awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC" | grep -q 'selectNewestInstallSource' || fail "installMacApp must call selectNewestInstallSource"
awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC" | grep -q 'fetchLatestRemoteReleaseSha' || fail "installMacApp must perform a fresh remote release check"
! (awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC" | grep -qE 'quitCompletely|NSApp\.terminate') || fail "installMacApp must never quit Hive"
! (awk '/func standaloneInstallScript/,/^    \}/' "$SYNC" | grep -v '^[[:space:]]*//' | grep -q "'") || fail "standaloneInstallScript must not contain single quotes (embedded inside sh -c)"
PAGES="$ROOT/automation/desktop/mac/Pages.swift"
HUD="$ROOT/automation/desktop/mac/ApprovalsHUD.swift"
avail_line=$(grep -n 'if s\.macUpdateAvailable || s\.macUpdateInstalling {' "$PAGES" | head -n1 | cut -d: -f1)
restart_line=$(grep -n 'else if s\.macUpdateNeedsRestart {' "$PAGES" | head -n1 | cut -d: -f1)
[ -n "$avail_line" ] && [ -n "$restart_line" ] && [ "$avail_line" -lt "$restart_line" ] || fail "Pages.swift must check macUpdateAvailable || macUpdateInstalling before macUpdateNeedsRestart"
grep -q 'newerAvailable: Bool = false) -> Bool' "$HUD" || fail "ApprovalsHUD.swift shouldAutoRelaunch missing newerAvailable guard"
grep -q 'Install to Update' "$HUD" || fail "ApprovalsHUD.swift AppUpdateIndicator missing Install to Update action"
grep -q 'IdeStore\.shared\.installMacApp()' "$HUD" || fail "ApprovalsHUD.swift AppUpdateIndicator must trigger installMacApp"
grep -q 'IdeStore\.shared\.restartToApplyMacUpdate()' "$HUD" || fail "ApprovalsHUD.swift AppUpdateIndicator must apply staged updates via restartToApplyMacUpdate"
grep -q 'func staleSafariExtensionPaths(' "$IDE" || fail "HiveIDE.swift missing staleSafariExtensionPaths helper"
grep -q 'pluginkit.*-e.*use.*app.hive.mac.safari' "$IDE" || fail "HiveIDE.swift registerSafariExtension missing pluginkit -e use"
grep -q 'lsregisterPath' "$IDE" || fail "HiveIDE.swift registerSafariExtension missing lsregister"
ok "RuntimeSync.swift ($lines LOC), Pages.swift, ApprovalsHUD.swift & HiveIDE.swift enforce notarization, newest-version install, and Install-over-Restart priority"

# 3b. Behavioral Swift unit tests for pure update-phase / version-selection / HUD helpers (when swiftc is available)
if command -v swiftc >/dev/null 2>&1; then
  SWIFT_TEST="$TMP/update_logic_test.swift"
  {
    echo 'import Foundation'
    echo 'enum TestNS {'
    awk '/enum MacUpdatePhase:/,/nonisolated static func effectiveReadySha/' "$SYNC" | sed '/nonisolated static func effectiveReadySha/d'
    awk '/nonisolated static func effectiveReadySha/,/nonisolated static func isNotarizedAndStapled/' "$SYNC" | sed '/nonisolated static func isNotarizedAndStapled/d'
    awk '/nonisolated private static func isCandidateNewer/,/nonisolated private static func cacheBustedURL/' "$SYNC" | sed '/nonisolated private static func cacheBustedURL/d'
    echo '}'
    echo 'enum TestHUD {'
    awk '/nonisolated static func shouldAutoRelaunch/,/nonisolated static func transition/' "$HUD" | sed '/nonisolated static func transition/d'
    echo '}'
    cat <<'EOF'
@main struct Runner {
    static func main() {
        let t0 = Date(timeIntervalSince1970: 1_700_000_000)
        func pick(_ ready: String, rem: String?, remAncR: Bool = false, head: String?, headAncR: Bool = false, remAncH: Bool = false, headAncRmt: Bool = false, dirtyAt: TimeInterval? = nil, app: String? = nil, appAt: TimeInterval = 30, remAncA: Bool = false, headAncA: Bool = false) -> TestNS.InstallSourceChoice {
            TestNS.selectNewestInstallSource(effectiveReadySha: ready, baselineDate: t0, remoteSha: rem, remAncReady: remAncR, checkoutSha: head, headAncReady: headAncR, remAncHead: remAncH, headAncRem: headAncRmt, dirtyDate: dirtyAt.map { t0.addingTimeInterval($0) }, hasBuildScript: true, localAppSha: app, localAppDate: app != nil ? t0.addingTimeInterval(appAt) : nil, remAncApp: remAncA, headAncApp: headAncA)
        }
        precondition(TestNS.macUpdatePhase(staleOnDisk: false, stagedPending: false, newerSourceAvailable: false) == .upToDate)
        precondition(TestNS.macUpdatePhase(staleOnDisk: true, stagedPending: false, newerSourceAvailable: false) == .readyToRestart)
        precondition(TestNS.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: false) == .readyToRestart)
        precondition(TestNS.macUpdatePhase(staleOnDisk: true, stagedPending: false, newerSourceAvailable: true) == .available)
        precondition(TestNS.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: true) == .available)
        precondition(TestNS.effectiveReadySha(runningSha: "aaaaaaa", diskSha: "bbbbbbb", pendingSha: "ccccccc", staleOnDisk: true, stagedPending: true) == "ccccccc" && TestNS.effectiveReadySha(runningSha: "aaaaaaa", diskSha: "bbbbbbb", pendingSha: "ccccccc", staleOnDisk: true, stagedPending: false) == "bbbbbbb" && TestNS.effectiveReadySha(runningSha: "aaaaaaa", diskSha: nil, pendingSha: nil, staleOnDisk: true, stagedPending: false) == "aaaaaaa")
        precondition(TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "ccccccc", pendingSha: "bbbbbbb", stagedPending: true, staleOnDisk: false, newerLocalSource: false) && !TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "bbbbbbb", pendingSha: "bbbbbbb", stagedPending: true, staleOnDisk: false, newerLocalSource: false))
        precondition(TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "ccccccc", pendingSha: nil, stagedPending: false, staleOnDisk: true, newerLocalSource: false, diskSha: "bbbbbbb") && !TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "bbbbbbb", pendingSha: nil, stagedPending: false, staleOnDisk: true, newerLocalSource: false, diskSha: "bbbbbbb"))
        precondition(TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "ccccccc", pendingSha: nil, stagedPending: false, staleOnDisk: false, newerLocalSource: true) && !TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "bbbbbbb", pendingSha: "ccccccc", stagedPending: true, staleOnDisk: false, newerLocalSource: false, remoteAlreadyAncestor: true))
        precondition(TestNS.isLocalCheckoutNewer(runningSha: "aaaaaaa", checkoutSha: "ccccccc", pendingSha: nil, stagedPending: false, dirtyMacSwift: false, dirtyDate: nil, baselineDate: t0, hasBuildScript: true, diskSha: "bbbbbbb", staleOnDisk: true) && !TestNS.isLocalCheckoutNewer(runningSha: "aaaaaaa", checkoutSha: "bbbbbbb", pendingSha: nil, stagedPending: false, dirtyMacSwift: false, dirtyDate: nil, baselineDate: t0, hasBuildScript: true, diskSha: "bbbbbbb", staleOnDisk: true) && TestNS.isLocalCheckoutNewer(runningSha: "aaaaaaa", checkoutSha: "bbbbbbb", pendingSha: nil, stagedPending: false, dirtyMacSwift: true, dirtyDate: t0.addingTimeInterval(20), baselineDate: t0, hasBuildScript: true, diskSha: "bbbbbbb", staleOnDisk: true))
        precondition(pick("aaaaaaa", rem: "ccccccc", head: "bbbbbbb", headAncRmt: true, app: "bbbbbbb", headAncA: true) == .downloadRemote("ccccccc") && pick("aaaaaaa", rem: "ccccccc", head: "ddddddd", remAncH: true, app: "bbbbbbb") == .buildLocal && pick("aaaaaaa", rem: "ccccccc", head: "ddddddd", remAncH: true, app: "ddddddd", remAncA: true, headAncA: true) == .stageLocalApp)
        precondition(pick("ccccccc", rem: "ccccccc", remAncR: true, head: "ccccccc", headAncR: true, remAncH: true, headAncRmt: true, dirtyAt: 40, app: "ccccccc", appAt: 10, remAncA: true, headAncA: true) == .buildLocal && pick("ccccccc", rem: "ccccccc", remAncR: true, head: "ccccccc", headAncR: true, remAncH: true, headAncRmt: true, dirtyAt: 20, app: "ccccccc", appAt: 30, remAncA: true, headAncA: true) == .stageLocalApp)
        precondition(pick("aaaaaaa", rem: "ccccccc", head: "eeeeeee") == .downloadRemote("ccccccc") && pick("aaaaaaa", rem: "ccccccc", head: "ccccccc", remAncH: true, headAncRmt: true) == .downloadRemote("ccccccc") && pick("aaaaaaa", rem: "ccccccc", head: "ccccccc", remAncH: true, headAncRmt: true, app: "ccccccc", remAncA: true, headAncA: true) == .stageLocalApp && pick("ccccccc", rem: "ccccccc", remAncR: true, head: "ccccccc", headAncR: true, remAncH: true, headAncRmt: true) == .none)
        let cargoLog = """
        [phase 2/5] Building Rust binaries (hive, hive-server)
           Compiling hive-server v0.1.0 (/Users/you/hive/cloud/server)
        \u{001B}[1m\u{001B}[31merror[E0425]\u{001B}[0m: cannot find value `missing_fn` in this scope
          --> cloud/server/src/http.rs:42:9
        warning: `hive-server` generated 1 warning
        error: could not compile `hive-server` (bin "hive-server") due to 1 previous error
        """
        precondition(TestNS.extractBuildErrorLine(from: cargoLog) == "error[E0425]: cannot find value `missing_fn` in this scope")
        let swiftLog = """
        10 | let s = "ignored: error: string literal"
        automation/desktop/mac/RuntimeSync.swift:42:9: error: cannot find 'bar' in scope
        error: build failed
        """
        precondition(TestNS.extractBuildErrorLine(from: swiftLog) == "automation/desktop/mac/RuntimeSync.swift:42:9: error: cannot find 'bar' in scope")
        precondition(TestNS.extractBuildErrorLine(from: "Compiling...\nerror: could not compile `hive`") == "error: could not compile `hive`")
        let logDir = NSTemporaryDirectory() + "hive-update-log-test-\(UUID().uuidString)"
        let logFile = logDir + "/last-update-build.log"
        defer { try? FileManager.default.removeItem(atPath: logDir) }
        let wipErr = TestNS.formatLocalBuildFailure(output: cargoLog, hasLocalWipEdits: true, writeLogTo: logFile)
        precondition(TestNS.isUpdateFailureDetail(wipErr) && wipErr.contains("uncommitted edits") && wipErr.contains("error[E0425]: cannot find value `missing_fn` in this scope") && wipErr.contains("last-update-build.log"))
        precondition((try? String(contentsOfFile: logFile, encoding: .utf8)) == cargoLog)
        let cleanErr = TestNS.formatLocalBuildFailure(output: swiftLog, hasLocalWipEdits: false)
        precondition(TestNS.isUpdateFailureDetail(cleanErr) && !cleanErr.contains("uncommitted edits") && cleanErr.contains("cannot find 'bar' in scope"))
        precondition(TestNS.effectiveUpdateDetail(phase: .available, defaultDetail: "Local checkout has updates", lastInstallError: wipErr) == wipErr)
        precondition(TestNS.effectiveUpdateDetail(phase: .readyToRestart, defaultDetail: "Installed", lastInstallError: wipErr) == "Installed")
        precondition(TestNS.effectiveUpdateDetail(phase: .upToDate, defaultDetail: "Up to date", lastInstallError: wipErr) == "Up to date")
        precondition(!TestNS.isUpdateFailureDetail("Local checkout has updates") && TestNS.isUpdateFailureDetail("Install failed: offline"))
        precondition(TestNS.fallbackRemoteReleaseSha(forceLocalBuild: false, failedChoice: .buildLocal, effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == "ccccccc")
        precondition(TestNS.fallbackRemoteReleaseSha(forceLocalBuild: false, failedChoice: .buildLocal, effectiveReadySha: "aaaaaaa", remoteSha: "aaaaaaa", remAncReady: false) == nil)
        precondition(TestNS.fallbackRemoteReleaseSha(forceLocalBuild: false, failedChoice: .buildLocal, effectiveReadySha: "ccccccc", remoteSha: "bbbbbbb", remAncReady: true) == nil)
        precondition(TestNS.fallbackRemoteReleaseSha(forceLocalBuild: true, failedChoice: .buildLocal, effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == nil)
        precondition(TestNS.fallbackRemoteReleaseSha(forceLocalBuild: false, failedChoice: .downloadRemote("ccccccc"), effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == nil)
        precondition(!TestHUD.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, newerAvailable: true) && TestHUD.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, newerAvailable: false) && TestHUD.primaryActionTitle(newerAvailable: true, installing: false) == "Install to Update" && TestHUD.primaryActionTitle(newerAvailable: true, installing: true) == "Installing…" && TestHUD.primaryActionTitle(newerAvailable: false, installing: false) == "Restart to Update" && TestHUD.headlineText(version: "1.889", newerAvailable: true, installing: false) == "Newer Hive update available" && TestHUD.headlineText(version: "1.889", newerAvailable: false, installing: false, stagedPending: true) == "Hive update is ready")
        print("SWIFT_OK")
    }
}
EOF
  } > "$SWIFT_TEST"
  swiftc -parse-as-library -o "$TMP/update_logic_test" "$SWIFT_TEST" || fail "Swift behavioral update test failed to compile"
  out="$("$TMP/update_logic_test")"
  [ "$out" = "SWIFT_OK" ] || fail "Swift behavioral update test did not print SWIFT_OK (got: $out)"
  ok "Swift behavioral tests for macUpdatePhase, effectiveReadySha, isRemoteReleaseNewer, isLocalCheckoutNewer, selectNewestInstallSource & AppUpdateIndicator pass"
else
  echo "SKIP: swiftc not installed in this environment"
fi

# 4. .github/workflows YAML & CI speedup checks
if python3 -c "import yaml" >/dev/null 2>&1; then
  python3 - "$REL" "$ROOT/.github/workflows/check.yml" "$ROOT/.github/workflows/phone.yml" <<'PY'
import sys, yaml
for wf in sys.argv[1:]:
    with open(wf, "r", encoding="utf-8") as f:
        wraw = f.read()
    yaml.safe_load(wraw)
    assert "macos-15-intel" not in wraw, f"{wf} still references macos-15-intel"
with open(sys.argv[1], "r", encoding="utf-8") as f:
    raw = f.read()
doc = yaml.safe_load(raw)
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
else
  ruby -ryaml - "$REL" "$ROOT/.github/workflows/check.yml" "$ROOT/.github/workflows/phone.yml" <<'RB'
ARGV.each do |wf|
  wraw = File.read(wf)
  YAML.safe_load(wraw, aliases: true)
  abort "#{wf} still references macos-15-intel" if wraw.include?("macos-15-intel")
end
doc = YAML.safe_load(File.read(ARGV[0]), aliases: true)
mac = doc["jobs"]["mac"]
abort "expected mac runs-on macos-15, got #{mac['runs-on']}" unless mac["runs-on"] == "macos-15"
steps_run = mac["steps"].map { |s| s["run"].to_s }.join("\n")
[
  "aarch64-apple-darwin",
  "x86_64-apple-darwin",
  "lipo -create",
  "spctl -a -vv",
  "xcrun stapler validate",
  "notarize_pair app.zip notary-app.log server.zip notary-server.log",
  "notarize_pair out/Hive-Server.dmg notary-server-dmg.log out/Hive-Mac.dmg notary-mac-dmg.log",
  'wait "$p1"',
  'wait "$p2"'
].each { |needle| abort "missing #{needle}" unless steps_run.include?(needle) }
RB
fi
ok "release.yml is valid YAML, uses macos-15, preserves universal builds + spctl, and parallelizes notarization"

echo "ALL $pass CHECKS PASSED"
