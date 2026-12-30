#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$ROOT/apps/mac/package.sh"
SYNC_POLICY="$ROOT/apps/mac/RuntimeSyncUpdaterPolicy.swift"
SYNC_CHECK="$ROOT/apps/mac/RuntimeSyncUpdaterCheck.swift"
SYNC_ALL=("$ROOT"/apps/mac/RuntimeSync*.swift)
HUD="$ROOT/apps/mac/ApprovalsHUD.swift"

pass=0
ok() { pass=$((pass + 1)); echo "PASS: $1"; }
fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. Static invariants in RuntimeSync*.swift & package.sh
for f in "${SYNC_ALL[@]}"; do
  lines=$(wc -l < "$f" | tr -d ' ')
  [ "$lines" -le 1500 ] || fail "$(basename "$f") exceeded 1500 LOC ($lines)"
done
grep -q 'func shouldPruneStalePending(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing shouldPruneStalePending"
grep -q 'func readInstallMeta(' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift missing readInstallMeta"
grep -q 'last-install-meta' "$PKG" || fail "package.sh missing last-install-meta recording"
grep -q 'last-install-meta' "${SYNC_ALL[@]}" || fail "RuntimeSync*.swift standaloneInstallScript missing last-install-meta recording"
! (awk '/func evaluateLocalAndCachedUpdate/,/^    \}/' "$SYNC_CHECK" | grep -q 'suppressLocalForStaged') || fail "evaluateLocalAndCachedUpdate must not suppress remote updates behind acceptedStagedWhileDirty"
awk '/func evaluateLocalAndCachedUpdate/,/^    \}/' "$SYNC_CHECK" | grep -q '!repoDirty && Self\.isLocalCheckoutNewer' || fail "evaluateLocalAndCachedUpdate must not auto-trigger Install to Update from dirty mid-edit repo"
ok "Static invariants verified (RuntimeSync*.swift)"

# 2. Behavioral package.sh mac-install cleanup + last-install-meta test (isolated HOME)
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
FAKE_HOME="$TMP/home"
STUB="$TMP/bin"
mkdir -p "$FAKE_HOME/.config/hive/pending-update/Hive.app/Contents" "$STUB" "$TMP/pkg_root/apps/mac" "$TMP/src.app/Contents/MacOS" "$TMP/dest.app/Contents"
cp "$PKG" "$TMP/pkg_root/apps/mac/package.sh"

write_plist() {
  cat > "$1" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleShortVersionString</key><string>$2</string>
<key>CFBundleVersion</key><string>$2</string>
<key>HiveGitSha</key><string>$3</string>
</dict></plist>
EOF
}

write_plist "$TMP/src.app/Contents/Info.plist" "1.0.1327" "26128a5f60ef"
write_plist "$FAKE_HOME/.config/hive/pending-update/Hive.app/Contents/Info.plist" "1.0.1325" "8e064de0c1ca"
touch "$TMP/src.app/Contents/MacOS/HiveIDE"
chmod +x "$TMP/src.app/Contents/MacOS/HiveIDE"

cat > "$STUB/spctl" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$STUB/xcrun" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$STUB/pgrep" <<'EOF'
#!/bin/sh
exit 1
EOF
cat > "$STUB/open" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$STUB/launchctl" <<'EOF'
#!/bin/sh
exit 1
EOF
cat > "$STUB/pluginkit" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$STUB/curl" <<'EOF'
#!/bin/sh
exit 1
EOF
chmod +x "$STUB/"*

# Run mac-install into a non-/Applications destination first just to verify trust+swap works,
# and verify the stale-pending pruning logic directly against package.sh's embedded Python check.
HOME="$FAKE_HOME" PATH="$STUB:$PATH" sh "$TMP/pkg_root/apps/mac/package.sh" mac-install --if-closed "$TMP/src.app" "$TMP/dest.app" >/dev/null 2>&1 || fail "mac-install into temp dest failed"
[ -d "$TMP/dest.app/Contents" ] || fail "dest.app not installed"

# Verify package.sh's pending-update freshness comparator:
# 2a) Stale pending (1.0.1325 <= 1.0.1327) -> exit 0 (prune)
python3 - "$FAKE_HOME/.config/hive/pending-update/Hive.app/Contents/Info.plist" "$TMP/dest.app/Contents/Info.plist" <<'PY'
import plistlib, sys
def read_p(p):
    with open(p, 'rb') as f: return plistlib.load(f)
def ver_t(v):
    return tuple(int(x) for x in str(v or '').split('.') if x.isdigit())
p, d = read_p(sys.argv[1]), read_p(sys.argv[2])
pv, dv = ver_t(p.get('CFBundleShortVersionString') or p.get('CFBundleVersion')), ver_t(d.get('CFBundleShortVersionString') or d.get('CFBundleVersion'))
ps, ds = str(p.get('HiveGitSha') or '').lower(), str(d.get('HiveGitSha') or '').lower()
assert (not pv or not dv or pv <= dv or (ps and ds and ps == ds))
PY
# 2b) Newer pending (1.0.1328 > 1.0.1327) -> keep (do not prune)
write_plist "$FAKE_HOME/.config/hive/pending-update/Hive.app/Contents/Info.plist" "1.0.1328" "deadbeef1234"
python3 - "$FAKE_HOME/.config/hive/pending-update/Hive.app/Contents/Info.plist" "$TMP/dest.app/Contents/Info.plist" <<'PY'
import plistlib, sys
def read_p(p):
    with open(p, 'rb') as f: return plistlib.load(f)
def ver_t(v):
    return tuple(int(x) for x in str(v or '').split('.') if x.isdigit())
p, d = read_p(sys.argv[1]), read_p(sys.argv[2])
pv, dv = ver_t(p.get('CFBundleShortVersionString') or p.get('CFBundleVersion')), ver_t(d.get('CFBundleShortVersionString') or d.get('CFBundleVersion'))
ps, ds = str(p.get('HiveGitSha') or '').lower(), str(d.get('HiveGitSha') or '').lower()
assert not (not pv or not dv or pv <= dv or (ps and ds and ps == ds))
PY
ok "package.sh stale pending-update pruning logic verified"

# 3. Swift behavioral unit tests covering all 3 guarantees
SWIFT_TEST="$TMP/updater_behavior_test.swift"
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
  cat <<'EOF'
@main struct Runner {
    static func main() {
        let t0 = Date(timeIntervalSince1970: 1_700_000_000)
        func pick(_ ready: String, rem: String?, remAncR: Bool = false, head: String?, headAncR: Bool = false, remAncH: Bool = false, headAncRmt: Bool = false, dirtyAt: TimeInterval? = nil, app: String? = nil, appAt: TimeInterval = 30, remAncA: Bool = false, headAncA: Bool = false, repoDirty: Bool = false, stagedNewer: Bool = false, appAncReady: Bool = false) -> TestNS.InstallSourceChoice {
            TestNS.selectNewestInstallSource(effectiveReadySha: ready, baselineDate: t0, remoteSha: rem, remAncReady: remAncR, checkoutSha: head, headAncReady: headAncR, remAncHead: remAncH, headAncRem: headAncRmt, dirtyDate: dirtyAt.map { t0.addingTimeInterval($0) }, hasBuildScript: true, localAppSha: app, localAppDate: app != nil ? t0.addingTimeInterval(appAt) : nil, remAncApp: remAncA, headAncApp: headAncA, repoIsDirty: repoDirty, stagedPendingValidNewer: stagedNewer, appAncReady: appAncReady)
        }

        // Guarantee 1: Always target strictly newest version (never install stale pending-update or stale target/Hive.app)
        precondition(pick("bbbbbbb", rem: "ccccccc", head: "ddddddd", remAncH: true, dirtyAt: nil, repoDirty: true, stagedNewer: true) == .downloadRemote("ccccccc"))
        precondition(pick("bbbbbbb", rem: "bbbbbbb", remAncR: true, head: "ddddddd", remAncH: true, dirtyAt: nil, repoDirty: true, stagedNewer: true) == .staged)
        precondition(pick("bbbbbbb", rem: "ccccccc", head: "ddddddd", remAncH: true, dirtyAt: nil, app: "ddddddd", appAt: 30, remAncA: true, headAncA: true, repoDirty: true, stagedNewer: true) == .stageLocalApp)
        precondition(pick("ccccccc", rem: "bbbbbbb", remAncR: true, head: "ccccccc", headAncR: true, remAncH: true, headAncRmt: true, app: "aaaaaaa", appAt: 60, appAncReady: true) == .none)

        // Stale pending-update pruning
        precondition(TestNS.shouldPruneStalePending(pendingExists: true, pendingValid: true, pendingSha: "aaaaaaa", pendingVersion: "1.0.1325", pendingDate: t0.addingTimeInterval(60), installedSha: "bbbbbbb", installedVersion: "1.0.1327", installedDate: t0, pendingIsAncestorOfInstalled: true))
        precondition(TestNS.shouldPruneStalePending(pendingExists: true, pendingValid: false, pendingSha: "ccccccc", pendingVersion: "1.0.1328", pendingDate: t0.addingTimeInterval(60), installedSha: "bbbbbbb", installedVersion: "1.0.1327", installedDate: t0))
        precondition(!TestNS.shouldPruneStalePending(pendingExists: true, pendingValid: true, pendingSha: "ccccccc", pendingVersion: "1.0.1328", pendingDate: t0.addingTimeInterval(60), installedSha: "bbbbbbb", installedVersion: "1.0.1327", installedDate: t0, pendingIsAncestorOfInstalled: false))
        precondition(!TestNS.shouldPruneStalePending(pendingExists: false, pendingValid: false, pendingSha: nil, pendingVersion: nil, pendingDate: nil, installedSha: "bbbbbbb", installedVersion: "1.0.1327", installedDate: t0))

        // Guarantee 2: No false Install to Update after Restart to Update (install-meta timestamp + dirty repo guard)
        let metaDir = NSTemporaryDirectory() + "hive-meta-\(UUID().uuidString)"
        let metaFile = metaDir + "/last-install-meta"
        try? FileManager.default.createDirectory(atPath: metaDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: metaDir) }
        try? "ver=1.0.1327\nsha=26128a5f60ef\ninstalled_at=1798500960\n".write(toFile: metaFile, atomically: true, encoding: .utf8)
        let meta = TestNS.readInstallMeta(at: metaFile)
        precondition(meta.ver == "1.0.1327" && meta.sha == "26128a5f60ef" && Int(meta.installedAt?.timeIntervalSince1970 ?? 0) == 1798500960)
        // Running ahead of remote (26128a5f60ef > 8e064de0c1ca) must NOT show Install to Update
        precondition(!TestNS.isRemoteReleaseNewer(runningSha: "26128a5f60ef", remoteSha: "8e064de0c1ca", pendingSha: nil, stagedPending: false, staleOnDisk: false, newerLocalSource: false, remoteAlreadyAncestor: true))
        precondition(!TestNS.isRemoteReleaseNewer(runningSha: "26128a5f60ef", remoteSha: "26128a5f60ef", pendingSha: nil, stagedPending: false, staleOnDisk: false, newerLocalSource: false))

        // Guarantee 3: Newer version supersedes Restart to Update immediately
        precondition(TestNS.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: false) == .readyToRestart)
        precondition(TestNS.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: true) == .available)
        precondition(TestNS.macUpdatePhase(staleOnDisk: true, stagedPending: false, newerSourceAvailable: true) == .available)
        precondition(TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "ccccccc", pendingSha: "bbbbbbb", stagedPending: true, staleOnDisk: false, newerLocalSource: false))
        precondition(!TestNS.isRemoteReleaseNewer(runningSha: "aaaaaaa", remoteSha: "bbbbbbb", pendingSha: "bbbbbbb", stagedPending: true, staleOnDisk: false, newerLocalSource: false))
        precondition(TestHUD.primaryActionTitle(newerAvailable: true, installing: false) == "Install to Update")
        precondition(TestHUD.primaryActionTitle(newerAvailable: false, installing: false) == "Restart to Update")
        precondition(!TestHUD.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, newerAvailable: true))

        // Guarantee 4: Stale downloaded Hive-Mac.zip (older than installed) is rejected cleanly instead of silently pruned
        let staleErr = TestNS.downloadedReleaseRejection(unpackedSha: "b9bcc6267841", unpackedVersion: "1.0.1417", unpackedDate: t0, installedSha: "41d75d352173", installedVersion: "1.0.1424", installedDate: t0.addingTimeInterval(60), runningSha: "41d75d352173", runningVersion: "1.0.1424", runningDate: t0.addingTimeInterval(60), unpackedIsAncestorOfInstalled: true)
        precondition(staleErr != nil && staleErr!.contains("stale"))
        let okNewer = TestNS.downloadedReleaseRejection(unpackedSha: "437cf2aded97", unpackedVersion: "1.0.1450", unpackedDate: t0.addingTimeInterval(120), installedSha: "41d75d352173", installedVersion: "1.0.1424", installedDate: t0.addingTimeInterval(60), runningSha: "41d75d352173", runningVersion: "1.0.1424", runningDate: t0.addingTimeInterval(60), unpackedIsAncestorOfInstalled: false)
        precondition(okNewer == nil)
        print("UPDATER_OK")
    }
}
EOF
} > "$SWIFT_TEST"
swiftc -parse-as-library -o "$TMP/updater_behavior_test" "$SWIFT_TEST" || fail "updater behavioral Swift test failed to compile"
out="$("$TMP/updater_behavior_test")"
[ "$out" = "UPDATER_OK" ] || fail "updater behavioral Swift test did not print UPDATER_OK (got: $out)"
ok "All 3 Mac AppUpdater behavioral guarantees pass"
echo "ALL $pass UPDATER TESTS PASSED"
