#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$ROOT/apps/mac/package.sh"
SYNC_POLICY="$ROOT/apps/mac/RuntimeSyncUpdaterPolicy.swift"
SYNC_CHECK="$ROOT/apps/mac/RuntimeSyncUpdaterCheck.swift"
SYNC_UPDATER="$ROOT/apps/mac/RuntimeSyncUpdater.swift"
SYNC_ALL=("$ROOT"/apps/mac/RuntimeSync*.swift)
IDE_ALL=("$ROOT"/apps/mac/HiveIDE*.swift)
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
for p in 'harness' 'system' 'contracts' 'Cargo.toml' 'Cargo.lock'; do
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
grep -q 'Contents/Resources/web' "$PKG" || fail "package.sh must bundle shared Svelte 5 web assets into Contents/Resources/web"
grep -q 'apps/ui/dist' "$PKG" || fail "package.sh must source Svelte 5 bundle from apps/ui/dist"
grep -q 'notarize-v2' "$PKG" || fail "package.sh bundle_sign_hash must track Contents/Resources/web"
grep -q 'restore_installed_safari' "$PKG" || fail "package.sh missing build-time restore_installed_safari hygiene"
grep -q 'unregister_bundle_safari' "$PKG" || fail "package.sh missing build-time unregister_bundle_safari hygiene"
grep -q 'trap cleanup_build EXIT INT TERM' "$PKG" || fail "package.sh missing cleanup_build EXIT trap for Safari PlugInKit hygiene"
pkg_lines=$(wc -l < "$PKG" | tr -d ' ')
[ "$pkg_lines" -le 500 ] || fail "package.sh exceeded 500 LOC ($pkg_lines)"
ok "package.sh enforces notarization+stapling, bundles Svelte 5 web assets, always rebuilds Safari.appex, cleans/enables pluginkit (including build-time restore), and stays <=500 LOC"

# 2b. Behavioral check on mac-install trust gate using stubbed macOS tools
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
STUB="$TMP/bin"
mkdir -p "$STUB" "$TMP/fake.app/Contents" "$TMP/pkg_root/apps/mac"
cp "$PKG" "$TMP/pkg_root/apps/mac/package.sh"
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
if PATH="$STUB:$PATH" STUB_SPCTL_OK=0 STUB_STAPLER_OK=1 sh "$TMP/pkg_root/apps/mac/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed bundle failing spctl"
fi
# Case B: spctl passes but missing stapled ticket must be refused (exit 1)
if PATH="$STUB:$PATH" STUB_SPCTL_OK=1 STUB_STAPLER_OK=0 sh "$TMP/pkg_root/apps/mac/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1; then
  fail "mac-install allowed unstapled bundle"
fi
# Case C: both spctl and stapler validate pass -> hits open-app exit 2
set +e
PATH="$STUB:$PATH" STUB_SPCTL_OK=1 STUB_STAPLER_OK=1 sh "$TMP/pkg_root/apps/mac/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1
rc=$?
set -e
[ "$rc" = "2" ] || fail "expected notarized+stapled bundle to pass trust gate (exit 2), got exit $rc"
# Case D: explicit HIVE_ALLOW_UNNOTARIZED=1 override -> hits open-app exit 2
set +e
PATH="$STUB:$PATH" STUB_SPCTL_OK=0 STUB_STAPLER_OK=0 HIVE_ALLOW_UNNOTARIZED=1 sh "$TMP/pkg_root/apps/mac/package.sh" mac-install "$TMP/fake.app" "$TMP/dest.app" >/dev/null 2>&1
rc=$?
set -e
[ "$rc" = "2" ] || fail "expected HIVE_ALLOW_UNNOTARIZED=1 override to pass trust gate (exit 2), got exit $rc"
ok "mac-install trust gate behavioral tests pass"

# 3. RuntimeSync*.swift, WebBridge.swift & HiveIDE*.swift checks
for f in "${SYNC_ALL[@]}"; do
  lines=$(wc -l < "$f" | tr -d ' ')
  [ "$lines" -le 1500 ] || fail "$(basename "$f") exceeded 1500 LOC ($lines)"
done
! grep -q 'JSONSerialization\.data(withJSONObject:' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift contains raw JSONSerialization.data"
! grep -qE 'HiveLocalFast|isTrustedLocalFastBundle|isAllowedLocalFastPath|allowLocalFast' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift must NOT contain unnotarized local-fast bypasses"
grep -q 'func isNotarizedAndStapled(at path: String) -> Bool' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing isNotarizedAndStapled"
grep -q '"stapler", "validate"' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing xcrun stapler validate check"
grep -q 'func stageNotarizedApp(from source: String, to pending: String, minExeDate: Date, unnotarizedError: String)' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift altered stageNotarizedApp signature"
grep -q 'func standaloneInstallScript(reopen: Bool)' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift altered standaloneInstallScript signature"
grep -q 'pluginkit -e use -i app.hive.mac.safari' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift standaloneInstallScript missing pluginkit -e use"
grep -q 'Hive.app.new' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift standaloneInstallScript missing stale Hive.app.new cleanup"
grep -q '"harness/browser", "apps/mac/package.sh"' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing Safari/package.sh dirty check"
grep -q 'HiveInstance.registerSafariExtension()' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift didWakeNotification missing registerSafariExtension"
grep -q 'func buildLocalFastMacUpdate()' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing buildLocalFastMacUpdate"
grep -q 'func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool)' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift altered macUpdatePhase signature"
grep -q 'newerSourceAvailable ? \.available : ((staleOnDisk || stagedPending) ? \.readyToRestart : \.upToDate)' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift macUpdatePhase must prioritize newerSourceAvailable over staleOnDisk/stagedPending"
grep -q 'func effectiveReadySha(runningSha: String?, diskSha: String?, pendingSha: String?, staleOnDisk: Bool, stagedPending: Bool)' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing effectiveReadySha"
grep -q 'func selectNewestInstallSource(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing selectNewestInstallSource"
grep -q 'func isStagedPendingNewerThanInstalled(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing isStagedPendingNewerThanInstalled"
grep -q 'func fallbackRemoteReleaseSha(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing fallbackRemoteReleaseSha"
grep -q 'func fallbackAfterLocalBuildFailure(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing fallbackAfterLocalBuildFailure"
grep -q 'func extractBuildErrorLine(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing extractBuildErrorLine"
grep -q 'last-update-build\.log' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing last-update-build.log capture"
grep -q 'lastInstallError' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing persistent lastInstallError state"
grep -q 'FileManager.default.fileExists(atPath: repoDir) ? repoDir : home' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift runLocalFastBuild must run from repoDir"
BRIDGE="$ROOT/apps/mac/WebBridge.swift"
SIDEBAR="$ROOT/apps/ui/src/components/shell/Sidebar.svelte"
grep -q 's\.macUpdateAvailable || s\.macUpdateInstalling || s\.macUpdateNeedsRestart' "$BRIDGE" || fail "WebBridge.swift must publish updateAvailable for available, installing, and staged restart states"
grep -q 'Restart to Update' "$SIDEBAR" || fail "Sidebar.svelte must render Restart to Update when staged update is ready"
grep -q 'fetchLatestRemoteReleaseSha' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing uncached fetchLatestRemoteReleaseSha"
! (awk '/func isRemoteReleaseNewer\(/,/^    \}/' "$SYNC_POLICY" | grep -qE 'guard !staleOnDisk|guard .*!stagedPending|!newerLocalSource') || fail "isRemoteReleaseNewer must not bail out when staleOnDisk, stagedPending, or newerLocalSource is true"
! (awk '/func refreshMacUpdateAvailability\(/,/^    \}/' "$SYNC_CHECK" | grep -q 'if local\.stale || local\.stagedPending') || fail "refreshMacUpdateAvailability must still check remote releases when stale/staged"
awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC_UPDATER" | grep -q 'selectNewestInstallSource' || fail "installMacApp must call selectNewestInstallSource"
awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC_UPDATER" | grep -q 'stagedPendingValidNewer' || fail "installMacApp must pass stagedPendingValidNewer dirty-repo guard"
awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC_UPDATER" | grep -q 'fallbackAfterLocalBuildFailure' || fail "installMacApp must call fallbackAfterLocalBuildFailure"
awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC_UPDATER" | grep -q 'fetchLatestRemoteReleaseSha' || fail "installMacApp must perform a fresh remote release check"
! (awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' "$SYNC_UPDATER" | grep -qE 'quitCompletely|NSApp\.terminate') || fail "installMacApp must never quit Hive"
! (awk '/func standaloneInstallScript/,/^    \}/' "$SYNC_CHECK" | grep -v '^[[:space:]]*//' | grep -q "'") || fail "standaloneInstallScript must not contain single quotes (embedded inside sh -c)"
HUD="$ROOT/apps/mac/ApprovalsHUD.swift"
grep -q 'let updateVer = (s\.macUpdateAvailable || s\.macUpdateInstalling) ? "Update" : ""' "$BRIDGE" || fail "WebBridge.swift must prioritize macUpdateAvailable || macUpdateInstalling over macUpdateNeedsRestart"
grep -q 'newerAvailable: Bool = false) -> Bool' "$HUD" || fail "ApprovalsHUD.swift shouldAutoRelaunch missing newerAvailable guard"
grep -q 'Install to Update' "$HUD" || fail "ApprovalsHUD.swift AppUpdateIndicator missing Install to Update action"
grep -q 'IdeStore\.shared\.installMacApp()' "$HUD" || fail "ApprovalsHUD.swift AppUpdateIndicator must trigger installMacApp"
grep -q 'IdeStore\.shared\.restartToApplyMacUpdate()' "$HUD" || fail "ApprovalsHUD.swift AppUpdateIndicator must apply staged updates via restartToApplyMacUpdate"
grep -q 'func staleSafariExtensionPaths(' "${IDE_ALL[@]}" || fail "HiveIDE*.swift missing staleSafariExtensionPaths helper"
grep -q 'func safariExtensionNeedsRepair(' "${IDE_ALL[@]}" || fail "HiveIDE*.swift missing safariExtensionNeedsRepair helper"
grep -q 'func ensureSafariExtensionRegisteredIfNeeded(' "${IDE_ALL[@]}" || fail "HiveIDE*.swift missing ensureSafariExtensionRegisteredIfNeeded watchdog helper"
grep -q 'HiveInstance\.ensureSafariExtensionRegisteredIfNeeded()' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing periodic Safari extension watchdog timer"
grep -q 'pluginkit.*-e.*use.*app.hive.mac.safari' "${IDE_ALL[@]}" || fail "HiveIDE*.swift registerSafariExtension missing pluginkit -e use"
grep -q 'lsregisterPath' "${IDE_ALL[@]}" || fail "HiveIDE*.swift registerSafariExtension missing lsregister"
ok "RuntimeSync*.swift, WebBridge.swift, ApprovalsHUD.swift & HiveIDE*.swift enforce notarization, newest-version install, and Install-over-Restart priority"

# 3b. Behavioral Swift unit tests for pure update-phase / version-selection / HUD helpers (when swiftc is available)
if command -v swiftc >/dev/null 2>&1; then
  SWIFT_TEST="$TMP/update_logic_test.swift"
  {
    echo 'import Foundation'
    echo 'enum TestNS {'
    awk '/enum MacUpdatePhase:/,/nonisolated static func effectiveReadySha/' "$SYNC_POLICY" | sed '/nonisolated static func effectiveReadySha/d'
    awk '/nonisolated static func effectiveReadySha/,/nonisolated static func isNotarizedAndStapled/' "$SYNC_POLICY" | sed '/nonisolated static func isNotarizedAndStapled/d'
    awk '/nonisolated private static func isCandidateNewer/,/nonisolated static func cacheBustedURL/' "$SYNC_POLICY" | sed '/nonisolated static func cacheBustedURL/d'
    echo '}'
    echo 'enum TestHUD {'
    awk '/nonisolated static func shouldAutoRelaunch/,/nonisolated static func transition/' "$HUD" | sed '/nonisolated static func transition/d'
    echo '}'
    echo 'enum TestSafari {'
    echo '    static let installedApp = "/Applications/Hive.app"'
    awk '/static func parentAppBundle\(/,/private static func runQuiet\(/' "$ROOT/apps/mac/HiveIDEShell.swift" | sed '/private static func runQuiet(/d'
    echo '}'
    cat <<'EOF'
@main struct Runner {
    static func main() {
        let t0 = Date(timeIntervalSince1970: 1_700_000_000)
        func pick(_ ready: String, rem: String?, remAncR: Bool = false, head: String?, headAncR: Bool = false, remAncH: Bool = false, headAncRmt: Bool = false, dirtyAt: TimeInterval? = nil, app: String? = nil, appAt: TimeInterval = 30, remAncA: Bool = false, headAncA: Bool = false, repoDirty: Bool = false, stagedNewer: Bool = false) -> TestNS.InstallSourceChoice {
            TestNS.selectNewestInstallSource(effectiveReadySha: ready, baselineDate: t0, remoteSha: rem, remAncReady: remAncR, checkoutSha: head, headAncReady: headAncR, remAncHead: remAncH, headAncRem: headAncRmt, dirtyDate: dirtyAt.map { t0.addingTimeInterval($0) }, hasBuildScript: true, localAppSha: app, localAppDate: app != nil ? t0.addingTimeInterval(appAt) : nil, remAncApp: remAncA, headAncApp: headAncA, repoIsDirty: repoDirty, stagedPendingValidNewer: stagedNewer)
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
        // Dirty-repo guard: prefer valid newer staged pending-update or remote release over compiling dirty mid-edit trees.
        precondition(TestNS.compareBundleVersions("1.0.1302", "1.0.1299") == .orderedDescending && TestNS.compareBundleVersions("1.0.1000", "1.0.999") == .orderedDescending && TestNS.compareBundleVersions("1.0.1299", "1.0.1302") == .orderedAscending && TestNS.compareBundleVersions("1.0.1302", "1.0.1302") == .orderedSame && TestNS.compareBundleVersions("bad", "1.0.1") == nil)
        precondition(!TestNS.isStagedPendingNewerThanInstalled(pendingValid: false, pendingSha: "bbbbbbb", pendingVersion: "1.0.1302", pendingDate: t0.addingTimeInterval(60), installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0))
        precondition(TestNS.isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: "aaaaaaa", pendingVersion: "1.0.1302", pendingDate: t0, installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0) && !TestNS.isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: "bbbbbbb", pendingVersion: "1.0.1298", pendingDate: t0.addingTimeInterval(60), installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0))
        precondition(TestNS.isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: "bbbbbbb", pendingVersion: "1.0.1299", pendingDate: t0, installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0, pendingIsAncestorOfInstalled: false) && !TestNS.isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: "bbbbbbb", pendingVersion: "1.0.1299", pendingDate: t0, installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0, pendingIsAncestorOfInstalled: true))
        precondition(TestNS.isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: "aaaaaaa", pendingVersion: "1.0.1299", pendingDate: t0.addingTimeInterval(60), installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0) && !TestNS.isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: "aaaaaaa", pendingVersion: "1.0.1299", pendingDate: t0, installedSha: "aaaaaaa", installedVersion: "1.0.1299", installedDate: t0))
        precondition(pick("bbbbbbb", rem: "bbbbbbb", remAncR: true, head: "ddddddd", remAncH: true, dirtyAt: 40, repoDirty: true, stagedNewer: true) == .staged && pick("bbbbbbb", rem: "ccccccc", head: "ddddddd", remAncH: true, dirtyAt: nil, repoDirty: true, stagedNewer: true) == .downloadRemote("ccccccc"))
        precondition(pick("aaaaaaa", rem: "ccccccc", head: "ddddddd", remAncH: true, dirtyAt: 40, app: "bbbbbbb", repoDirty: true, stagedNewer: false) == .downloadRemote("ccccccc") && pick("aaaaaaa", rem: "ccccccc", head: "ddddddd", remAncH: true, dirtyAt: nil, app: "bbbbbbb", repoDirty: true, stagedNewer: false) == .downloadRemote("ccccccc"))
        precondition(pick("ccccccc", rem: "ccccccc", remAncR: true, head: "ccccccc", headAncR: true, remAncH: true, headAncRmt: true, dirtyAt: 40, app: "ccccccc", appAt: 10, remAncA: true, headAncA: true, repoDirty: true, stagedNewer: false) == .buildLocal && pick("bbbbbbb", rem: "bbbbbbb", remAncR: true, head: "ddddddd", remAncH: true, repoDirty: false, stagedNewer: true) == .buildLocal)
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
        apps/mac/RuntimeSync.swift:42:9: error: cannot find 'bar' in scope
        error: build failed
        """
        precondition(TestNS.extractBuildErrorLine(from: swiftLog) == "apps/mac/RuntimeSync.swift:42:9: error: cannot find 'bar' in scope")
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
        precondition(TestNS.fallbackAfterLocalBuildFailure(forceLocalBuild: false, failedChoice: .buildLocal, stagedPendingValidNewer: true, effectiveReadySha: "aaaaaaa", remoteSha: "aaaaaaa", remAncReady: true) == .staged && TestNS.fallbackAfterLocalBuildFailure(forceLocalBuild: false, failedChoice: .buildLocal, stagedPendingValidNewer: true, effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == .staged)
        precondition(TestNS.fallbackAfterLocalBuildFailure(forceLocalBuild: false, failedChoice: .buildLocal, stagedPendingValidNewer: false, effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == .downloadRemote("ccccccc") && TestNS.fallbackAfterLocalBuildFailure(forceLocalBuild: false, failedChoice: .buildLocal, stagedPendingValidNewer: false, effectiveReadySha: "aaaaaaa", remoteSha: "aaaaaaa", remAncReady: true) == .none)
        precondition(TestNS.fallbackAfterLocalBuildFailure(forceLocalBuild: true, failedChoice: .buildLocal, stagedPendingValidNewer: true, effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == .none && TestNS.fallbackAfterLocalBuildFailure(forceLocalBuild: false, failedChoice: .downloadRemote("ccccccc"), stagedPendingValidNewer: true, effectiveReadySha: "aaaaaaa", remoteSha: "ccccccc", remAncReady: false) == .none)
        precondition(!TestHUD.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, newerAvailable: true) && TestHUD.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, newerAvailable: false) && TestHUD.primaryActionTitle(newerAvailable: true, installing: false) == "Install to Update" && TestHUD.primaryActionTitle(newerAvailable: true, installing: true) == "Installing…" && TestHUD.primaryActionTitle(newerAvailable: false, installing: false) == "Restart to Update" && TestHUD.headlineText(version: "1.889", newerAvailable: true, installing: false) == "Newer Hive update available" && TestHUD.headlineText(version: "1.889", newerAvailable: false, installing: false, stagedPending: true) == "Hive update is ready")
        let healthyPk = "+    app.hive.mac.safari(1.0.1481)\t059D30B8-33BB-4D04-893F-C1230FD7AE04\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n (1 plug-in)\n"
        let okRes = TestSafari.safariExtensionNeedsRepair(pluginkitOutput: healthyPk)
        precondition(!okRes.needsRepair && okRes.stalePaths.isEmpty)
        let missRes = TestSafari.safariExtensionNeedsRepair(pluginkitOutput: "  (no matches)\n")
        precondition(missRes.needsRepair && missRes.stalePaths.isEmpty)
        let disRes = TestSafari.safariExtensionNeedsRepair(pluginkitOutput: "-    app.hive.mac.safari(1.0.1481)\tUUID\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n")
        precondition(disRes.needsRepair && disRes.stalePaths.isEmpty)
        let unkRes = TestSafari.safariExtensionNeedsRepair(pluginkitOutput: "?    app.hive.mac.safari(1.0.1481)\tUUID\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n")
        precondition(unkRes.needsRepair && unkRes.stalePaths.isEmpty)
        let shadowPath = "/Users/you/hive/target/Hive.app/Contents/PlugIns/Safari.appex"
        let shadowRes = TestSafari.safariExtensionNeedsRepair(pluginkitOutput: "+    app.hive.mac.safari(1.0.1482)\tUUID\t2026-12-30 17:00:00 +0000\t\(shadowPath)\n")
        precondition(shadowRes.needsRepair && shadowRes.stalePaths == [shadowPath])
        let dupRes = TestSafari.safariExtensionNeedsRepair(pluginkitOutput: healthyPk + "+    app.hive.mac.safari(1.0.1482)\tUUID2\t2026-12-30 17:01:00 +0000\t\(shadowPath)\n")
        precondition(dupRes.needsRepair && dupRes.stalePaths == [shadowPath])
        precondition(TestSafari.parentAppBundle(for: shadowPath) == "/Users/you/hive/target/Hive.app")
        precondition(TestSafari.parentAppBundle(for: "/Applications/Hive.app.new/Contents/PlugIns/Safari.appex") == "/Applications/Hive.app.new")
        precondition(TestSafari.parentAppBundle(for: "/Applications/Hive.app/Contents/PlugIns/Safari.appex") == nil)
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

# 4. .github/workflows YAML, double-Mac waterfall collapse & local iOS crate CI guards
VERIFY_SH="$ROOT/scripts/verify-ci.sh"
PRE_PUSH="$ROOT/.githooks/pre-push"
bash -n "$VERIFY_SH" || fail "scripts/verify-ci.sh failed bash -n"
sh -n "$PRE_PUSH" || fail ".githooks/pre-push failed POSIX sh -n"
grep -q 'harness/phone/ios/Cargo\.toml' "$VERIFY_SH" || fail "verify-ci.sh missing explicit iOS Cargo.toml check"
grep -q 'cargo metadata --format-version 1 --no-deps' "$VERIFY_SH" || fail "verify-ci.sh missing nested Cargo.toml workspace sweep"
grep -q 'target_vendor="apple"' "$VERIFY_SH" || fail "verify-ci.sh missing cross-OS Apple target_vendor=apple compile guard"
grep -q 'scripts/verify-ci\.sh' "$PRE_PUSH" || fail ".githooks/pre-push must invoke scripts/verify-ci.sh"

if python3 -c "import yaml" >/dev/null 2>&1; then
  python3 - "$REL" "$ROOT/.github/workflows/check.yml" "$ROOT/.github/workflows/phone.yml" <<'PY'
import sys, yaml
for wf in sys.argv[1:]:
    with open(wf, "r", encoding="utf-8") as f:
        wraw = f.read()
    yaml.safe_load(wraw)
    assert "macos-15-intel" not in wraw, f"{wf} still references macos-15-intel"
rel_doc = yaml.safe_load(open(sys.argv[1], "r", encoding="utf-8"))
chk_doc = yaml.safe_load(open(sys.argv[2], "r", encoding="utf-8"))
phn_doc = yaml.safe_load(open(sys.argv[3], "r", encoding="utf-8"))

# Collapse check -> release double-Mac waterfall on main pushes
chk_mac_if = str(chk_doc["jobs"]["mac"].get("if", ""))
assert "github.event_name == 'push'" in chk_mac_if and "agenticaiuw/hive" in chk_mac_if, "check.yml mac job must skip redundant push build on upstream main"
chk_linux_run = "\n".join(s.get("run", "") for s in chk_doc["jobs"]["linux"]["steps"])
assert "hive-phone-launcher" in chk_linux_run and 'target_vendor="apple"' in chk_linux_run, "check.yml linux job must guard hive-phone-launcher + Apple cfg"

# release.yml single-Mac pass: verification + universal build + signing + parallel notarization + spctl
assert "workflow_run" in str(rel_doc.get("concurrency", {}).get("cancel-in-progress", "")), "release.yml must cancel superseded workflow_run builds"
gate_run = "\n".join(s.get("run", "") for s in rel_doc["jobs"]["gate"]["steps"])
assert "release_files=" in gate_run, "release.yml gate must skip commits with no release-affecting file changes"
mac = rel_doc["jobs"]["mac"]
assert mac["runs-on"] == "macos-15", f"expected mac runs-on macos-15, got {mac['runs-on']}"
steps_run = "\n".join(s.get("run", "") for s in mac["steps"])
for needle in [
    "cargo clippy --workspace --all-targets -- -D dead_code",
    "cargo test --workspace",
    "cargo test --manifest-path harness/phone/ios/Cargo.toml",
    "bash apps/mac/chat.test.sh",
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

# phone.yml concurrency isolates workflow_dispatch while cancelling superseded workflow_run/PR builds
phn_conc = phn_doc.get("concurrency", {})
assert "workflow_dispatch" in str(phn_conc.get("group", "")) and "workflow_dispatch" in str(phn_conc.get("cancel-in-progress", "")), "phone.yml concurrency must isolate workflow_dispatch and cancel superseded runs"
PY
else
  ruby -ryaml - "$REL" "$ROOT/.github/workflows/check.yml" "$ROOT/.github/workflows/phone.yml" <<'RB'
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
  "cargo test --manifest-path harness/phone/ios/Cargo.toml",
  "bash apps/mac/chat.test.sh",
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
RB
fi
ok "workflows collapse double-Mac waterfall, guard standalone iOS crate + Apple cfg, preserve universal notarized builds, and pass YAML validation"

echo "ALL $pass CHECKS PASSED"
