#!/bin/sh
# Packages Hive Desktop: `package.sh mac [out] [bin] [server]` (Hive.app + Safari.appex) or `package.sh windows [out]`.
set -e
cd "$(dirname "$0")/../.."
if [ "$1" = "windows" ]; then
  out="${2:-out}"
  mkdir -p "$out"
  cp target/release/hive.exe "$out/hive-windows.exe"
  if command -v dotnet >/dev/null 2>&1; then
    stage=$(mktemp -d)
    dotnet publish automation/desktop/windows/HiveIDE.csproj -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true -o "$stage"
    cp target/release/hive.exe "$stage/hive.exe"
    [ -f target/release/hive-server.exe ] && cp target/release/hive-server.exe "$stage/hive-server.exe"
    cp "$stage/HiveIDE.exe" "$out/HiveIDE-Windows.exe"
    (cd "$stage" && powershell.exe -NoProfile -Command "Compress-Archive -Path HiveIDE.exe,hive.exe,hive-server.exe -DestinationPath Hive-Windows.zip -Force" 2>/dev/null || zip -qr Hive-Windows.zip HiveIDE.exe hive.exe hive-server.exe 2>/dev/null || zip -qr Hive-Windows.zip HiveIDE.exe hive.exe)
    [ -f "$stage/Hive-Windows.zip" ] && cp "$stage/Hive-Windows.zip" "$out/Hive-Windows.zip"
    rm -rf "$stage"
  fi
  exit 0
fi
if [ "$1" = "mac-install" ]; then
  shift; src=${1:-target/Hive.app}; dest=${2:-/Applications/Hive.app}
  [ -d "$src" ] || { echo "Missing bundle: $src" >&2; exit 1; }
  if [ "${HIVE_ALLOW_UNNOTARIZED:-0}" != "1" ] && ! spctl -a -t exec -vv "$src" >/dev/null 2>&1; then
    echo "Refusing to install unnotarized $src (Safari hides unnotarized extensions). Run package.sh mac first." >&2; exit 1
  fi
  lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
  staged="${dest%/*}/.Hive.app.staging.$$"
  rm -rf "$staged"; ditto --noqtn "$src" "$staged"
  if [ -d "$dest" ]; then
    swift -e 'import Foundation; let fm = FileManager.default; _ = try fm.replaceItemAt(URL(fileURLWithPath: CommandLine.arguments[1]), withItemAt: URL(fileURLWithPath: CommandLine.arguments[2]), backupItemName: nil, options: [.usingNewMetadataOnly])' "$dest" "$staged"
  else
    mv "$staged" "$dest"
  fi
  for old in /tmp/Hive.app.old.* "$src"; do
    [ -d "$old" ] || continue
    [ -d "$old/Contents/PlugIns/Safari.appex" ] && /usr/bin/pluginkit -r "$old/Contents/PlugIns/Safari.appex" >/dev/null 2>&1 || true
    "$lsreg" -u "$old" >/dev/null 2>&1 || true
  done
  rm -rf /tmp/Hive.app.old.* 2>/dev/null || true
  "$lsreg" -f "$dest" >/dev/null 2>&1 || true
  if [ -d "$dest/Contents/PlugIns/Safari.appex" ]; then
    /usr/bin/pluginkit -a "$dest/Contents/PlugIns/Safari.appex" >/dev/null 2>&1 || true
    /usr/bin/pluginkit -e use -i app.hive.mac.safari >/dev/null 2>&1 || true
  fi
  # Never interrupt an active voice dictation mid-sentence: wait cleanly while ~/.config/hive/dictating exists.
  for _ in $(seq 1 45); do [ -f "$HOME/.config/hive/dictating" ] || break; sleep 1; done
  open -g -n "$dest" --args --replace --background
  if launchctl list app.hive.daemon >/dev/null 2>&1; then
    launchctl kickstart -k "gui/$(id -u)/app.hive.daemon" >/dev/null 2>&1 || true
  elif [ -x "$dest/Contents/MacOS/hive" ]; then
    nohup "$dest/Contents/MacOS/hive" daemon --background >/dev/null 2>&1 &
  fi
  for _ in 1 2 3 4 5 6; do curl -sf --max-time 1 http://127.0.0.1:8793/health >/dev/null 2>&1 && break; sleep 0.5; done
  if [ -n "${ANTIGRAVITY_LS_ADDRESS:-}" ] && [ -n "${ANTIGRAVITY_CSRF_TOKEN:-}" ]; then
    curl -sf --max-time 3 -H "Content-Type: application/json" -H "x-codeium-csrf-token: ${ANTIGRAVITY_CSRF_TOKEN}" -d '{"serverName":"hive_hive"}' "http://${ANTIGRAVITY_LS_ADDRESS}/exa.language_server_pb.LanguageServerService/RefreshMcpServers" >/dev/null 2>&1 || true
  fi
  echo "Installed notarized $dest"
  exit 0
fi
[ "$1" = "mac" ] && shift
out=${1:-target/Hive.app}; bin=${2:-target/release/hive}; server=${3:-target/release/hive-server}
new="$out.new"; ext="$out.new/Contents/PlugIns/Safari.appex"; tmp=$(mktemp -d)
ver="1.$(git rev-list --count HEAD 2>/dev/null || echo 0)"
rm -rf "$new"; mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources" "$ext/Contents/MacOS" "$ext/Contents/Resources"
plist() {
  cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$1</string><key>CFBundleExecutable</key><string>$2</string><key>CFBundlePackageType</key><string>$3</string>
<key>CFBundleName</key><string>Hive</string><key>CFBundleDisplayName</key><string>Hive</string><key>LSMinimumSystemVersion</key><string>13.0</string>
<key>CFBundleShortVersionString</key><string>$ver</string><key>CFBundleVersion</key><string>$ver</string>$4
</dict></plist>
EOF
}
cp "$bin" "$new/Contents/MacOS/hive"; cp "$server" "$new/Contents/MacOS/hive-server"
if [ -n "$CI" ]; then
  for a in arm64 x86_64; do swiftc -O -parse-as-library -target $a-apple-macos14 automation/desktop/mac/*.swift -o "$tmp/ide-$a"; done
  lipo -create -output "$new/Contents/MacOS/HiveIDE" "$tmp/ide-arm64" "$tmp/ide-x86_64"
else
  swiftc -O -parse-as-library -target "$(uname -m)-apple-macos14" automation/desktop/mac/*.swift -o "$new/Contents/MacOS/HiveIDE"
fi
plist app.hive.mac HiveIDE APPL '<key>CFBundleIconFile</key><string>Hive</string><key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict><key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>Hive</string><key>CFBundleURLSchemes</key><array><string>hive</string></array></dict></array><key>NSCalendarsUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSCalendarsFullAccessUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSRemindersUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSRemindersFullAccessUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSMicrophoneUsageDescription</key><string>Hive allows installed local voice add-ons to capture microphone input.</string><key>NSAppleEventsUsageDescription</key><string>Hive focuses the exact browser tab or app window when you click a rescue alert.</string>' >"$new/Contents/Info.plist"
icon=product-design/icon.png
mkdir "$tmp/Hive.iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}.png" >/dev/null
  [ $s -lt 512 ] && sips -z $((s * 2)) $((s * 2)) "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$tmp/Hive.iconset" -o "$new/Contents/Resources/Hive.icns"
cp product-design/inter.woff2 "$new/Contents/Resources/"
mkdir -p "$new/Contents/Resources/browser-ext"
cp -R automation/browser/. product-design/web/chat.js product-design/inter.woff2 "$ext/Contents/Resources/" && rm -f "$ext/Contents/Resources/browser.test.cjs" "$ext/Contents/Resources/chat.test.cjs" "$ext/Contents/Resources/SPECS.md"
cp -R "$ext/Contents/Resources/." "$new/Contents/Resources/browser-ext/"
plist app.hive.mac.safari HiveSafari XPC! '<key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.Safari.web-extension</string></dict>' >"$ext/Contents/Info.plist"
echo 'import Foundation' >"$tmp/Safari.swift"
for a in arm64 x86_64; do swiftc -O -parse-as-library -application-extension -module-name HiveSafari -target $a-apple-macos13 "$tmp/Safari.swift" -Xlinker -e -Xlinker _NSExtensionMain -o "$tmp/$a"; done
lipo -create -output "$ext/Contents/MacOS/HiveSafari" "$tmp/arm64" "$tmp/x86_64"
printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>com.apple.security.app-sandbox</key><true/></dict></plist>' >"$tmp/sandbox.plist"
printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/><key>com.apple.security.personal-information.calendars</key><true/><key>com.apple.security.automation.apple-events</key><true/></dict></plist>' >"$tmp/app.plist"
id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ { print $2; exit }')
sign() { if [ -n "$id" ]; then codesign -f -s "$id" -o runtime --timestamp "$@" || { [ -z "$CI" ] && codesign -f -s "$id" -o runtime --timestamp=none "$@"; }; else codesign -f -s - "$@"; fi; }
sign --entitlements "$tmp/app.plist" "$new/Contents/MacOS/hive"; sign "$new/Contents/MacOS/hive-server"; sign --entitlements "$tmp/sandbox.plist" "$ext"; sign --entitlements "$tmp/app.plist" "$new"
if [ -z "$CI" ] && [ -n "$id" ] && [ "${HIVE_SKIP_NOTARIZE:-0}" != "1" ] && xcrun notarytool history --keychain-profile "${HIVE_NOTARY_PROFILE:-hive}" >/dev/null 2>&1; then
  ditto -c -k --keepParent "$new" "$tmp/app.zip"
  ok=0
  for try in 1 2 3; do
    if xcrun notarytool submit "$tmp/app.zip" --keychain-profile "${HIVE_NOTARY_PROFILE:-hive}" --wait >"$tmp/notary.log" 2>&1 && grep -q "status: Accepted" "$tmp/notary.log"; then
      cat "$tmp/notary.log"; ok=1; break
    fi
    cat "$tmp/notary.log" >&2
    [ "$try" -lt 3 ] && sleep 5
  done
  if [ "$ok" != "1" ]; then rm -rf "$new" "$tmp"; echo "Notarization failed after 3 attempts; preserving existing $out" >&2; exit 1; fi
  xcrun stapler staple "$new" && xcrun stapler validate "$new" && spctl -a -t exec -vv "$new"
fi
[ -e "$out" ] && mv "$out" "$out.old"; mv "$new" "$out"; rm -rf "$out.old"
rm -rf "$tmp"
echo "$out"
