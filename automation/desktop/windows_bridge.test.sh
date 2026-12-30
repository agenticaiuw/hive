#!/bin/sh
# Static & contract verifier for the Windows Thin WebView2 Shell (automation/desktop/windows/).
set -eu
cd "$(dirname "$0")/../.."

WIN="automation/desktop/windows"
BRIDGE_TS="product-design/app/src/lib/bridge.ts"
fail() { echo "FAIL: $1" >&2; exit 1; }

# 1. Retired duplicated WPF pages file stays deleted
[ ! -f "$WIN/HiveIDE.Pages.cs" ] || fail "$WIN/HiveIDE.Pages.cs must stay deleted"

# 2. Every C# file stays <= 500 LOC
cs_count=0
for f in "$WIN"/*.cs; do
    [ -f "$f" ] || continue
    cs_count=$((cs_count + 1))
    lines=$(wc -l < "$f" | tr -d ' ')
    [ "$lines" -le 500 ] || fail "$f exceeds 500 LOC budget ($lines)"
done
[ "$cs_count" -ge 4 ] || fail "Expected modular C# shell files under $WIN (found $cs_count)"

# 3. Project configuration & WebView2 NuGet reference
grep -q '<TargetFramework>net10.0-windows</TargetFramework>' "$WIN/HiveIDE.csproj" \
    && grep -q '<UseWPF>true</UseWPF>' "$WIN/HiveIDE.csproj" \
    && grep -q 'PackageReference Include="Microsoft.Web.WebView2"' "$WIN/HiveIDE.csproj" \
    || fail "HiveIDE.csproj missing net10.0-windows WPF or Microsoft.Web.WebView2 package reference"

# 4. Thin WebView2 shell, virtual host, asset & authenticated proxy invariants
grep -q 'https://hive-app.local' "$WIN/HiveWebShell.cs" \
    && grep -q 'AddWebResourceRequestedFilter' "$WIN/HiveWebShell.cs" \
    && grep -q 'WebResourceRequested' "$WIN/HiveWebShell.cs" \
    && grep -q 'AddScriptToExecuteOnDocumentCreatedAsync' "$WIN/HiveWebShell.cs" \
    && grep -q 'Authorization' "$WIN/HiveWebShell.cs" \
    && grep -q 'X-Hive-Tz' "$WIN/HiveWebShell.cs" \
    && grep -q 'X-Hive-Tz-Offset' "$WIN/HiveWebShell.cs" \
    && grep -q 'HiveWin/1.0' "$WIN/HiveHost.cs" \
    && grep -q 'Range' "$WIN/HiveWebShell.cs" \
    && grep -q 'Content-Range' "$WIN/HiveWebShell.cs" \
    && grep -q 'If-None-Match' "$WIN/HiveWebShell.cs" \
    && grep -q 'ETag' "$WIN/HiveWebShell.cs" \
    && grep -q 'HasTraversal' "$WIN/HiveWebShell.cs" \
    && grep -q 'DefaultBackgroundColor' "$WIN/HiveWebShell.cs" \
    && grep -q 'WebView2' "$WIN/HiveIDE.cs" \
    || fail "HiveWebShell.cs / HiveIDE.cs missing WebView2 host or authenticated proxy invariants"

# 5. Native Windows capabilities preserved (single-instance, tray, daemon, local fallback, VM reconnect, hive:// deep links)
grep -q 'Mutex' "$WIN/HiveIDE.cs" \
    && grep -q 'NamedPipeServerStream' "$WIN/HiveHost.cs" \
    && grep -q 'NamedPipeClientStream' "$WIN/HiveHost.cs" \
    && grep -q 'NotifyIcon' "$WIN/HiveIDE.cs" \
    && grep -q '"Open Hive"' "$WIN/HiveIDE.cs" \
    && grep -q '"Quit Hive Completely"' "$WIN/HiveIDE.cs" \
    && grep -q 'ShowBalloonTip' "$WIN/HiveIDE.cs" \
    && grep -q '"daemon"' "$WIN/HiveHost.cs" \
    && grep -q '"local-start"' "$WIN/HiveHost.cs" \
    && grep -q '"reconnect-vm"' "$WIN/HiveHost.cs" \
    && grep -q 'ParseDeepLink' "$WIN/HiveHost.cs" \
    && grep -q 'nav:open' "$WIN/HiveIDE.cs" \
    && grep -q 'app:flushDrafts' "$WIN/HiveIDE.cs" \
    && grep -q 'host:status' "$WIN/WebBridge.cs" \
    && grep -q 'PostWebMessageAsJson' "$WIN/WebBridge.cs" \
    || fail "Missing required native Windows capability (mutex, tray, daemon, fallback, deep-link, or bridge events)"

# 6. Zero duplicated hand-drawn WPF views remain
if grep -qE 'RenderAgents|RenderChat|RenderPage|NeedsCard|ApprovalBanner|class LocalThread|RenderSubRail' "$WIN"/*.cs; then
    fail "Legacy hand-drawn WPF view symbols remain under $WIN"
fi

# 7. Exact bridge.ts <-> WebBridge.cs RPC & capability contract verification
python3 - "$BRIDGE_TS" "$WIN/WebBridge.cs" <<'PY'
import re, sys

ts_src = open(sys.argv[1], encoding="utf-8").read()
cs_src = open(sys.argv[2], encoding="utf-8").read()

ts_methods = sorted(set(re.findall(r"rpc\('([a-zA-Z0-9_.]+)'", ts_src)))
assert ts_methods, "No rpc('...') methods extracted from bridge.ts"

case_methods = set(re.findall(r'case\s+"([a-zA-Z0-9_.]+)":', cs_src))
supported_block = re.search(r'SupportedMethods\s*=\s*new\s+HashSet<string>[^{]*\{(.*?)\};', cs_src, re.S)
assert supported_block, "SupportedMethods set missing in WebBridge.cs"
supported_methods = set(re.findall(r'"([a-zA-Z0-9_.]+)"', supported_block.group(1)))

missing_cases = [m for m in ts_methods if m not in case_methods]
missing_supported = [m for m in ts_methods if m not in supported_methods]
assert not missing_cases, f"RPC methods missing switch case in WebBridge.cs: {missing_cases}"
assert not missing_supported, f"RPC methods missing in SupportedMethods in WebBridge.cs: {missing_supported}"

assert 'window.__hiveNativePlatform = \\"windows\\"' in cs_src, "Bootstrap must set window.__hiveNativePlatform = windows"
for cap in ["localGitDiff", "localFileRead", "fileReveal", "folderPicker", "autoUpdater", "localServerFallback", "nativeNotifications"]:
    assert re.search(rf'\["{cap}"\]\s*=\s*true', cs_src), f"Missing Windows capability {cap}=true in WebBridge.cs"

print(f"Verified {len(ts_methods)}/{len(ts_methods)} bridge.ts RPC methods and all Windows capabilities in WebBridge.cs")
PY

# 8. Packaging & MSIX web bundle guards
grep -q 'mkdir -p "\$stage/web"' automation/desktop/package.sh \
    && grep -q 'cp -R product-design/app/dist/. "\$stage/web/"' automation/desktop/package.sh \
    && grep -q 'cp product-design/icon.png product-design/inter.woff2 "\$stage/web/"' automation/desktop/package.sh \
    && grep -q 'web\\index.html' "$WIN/package-msix.ps1" \
    || fail "Windows packaging (package.sh / package-msix.ps1) missing Svelte 5 web bundle staging"
bash -n automation/desktop/package.sh || fail "automation/desktop/package.sh syntax error"

# 9. Optional dotnet compilation when SDK is installed on this host
if command -v dotnet >/dev/null 2>&1; then
    dotnet build "$WIN/HiveIDE.csproj" -c Release
    echo "PASS: windows_bridge.test.sh (including dotnet build)"
else
    echo "SKIP: dotnet not installed on $(uname -s); static + RPC contract checks passed"
    echo "PASS: windows_bridge.test.sh"
fi
