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
plist app.hive.mac HiveIDE APPL '<key>CFBundleIconFile</key><string>Hive</string><key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>Hive</string><key>CFBundleURLSchemes</key><array><string>hive</string></array></dict></array><key>NSCalendarsUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSCalendarsFullAccessUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSRemindersUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSRemindersFullAccessUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSMicrophoneUsageDescription</key><string>Hive allows installed local voice add-ons to capture microphone input.</string><key>NSAppleEventsUsageDescription</key><string>Hive focuses the exact browser tab or app window when you click a rescue alert.</string>' >"$new/Contents/Info.plist"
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
[ -e "$out" ] && mv "$out" "$out.old"; mv "$new" "$out"; rm -rf "$out.old"
if [ -z "$CI" ] && [ -n "$id" ] && [ "${HIVE_SKIP_NOTARIZE:-0}" != "1" ] && xcrun notarytool history --keychain-profile "${HIVE_NOTARY_PROFILE:-hive}" >/dev/null 2>&1; then
  ditto -c -k --keepParent "$out" "$tmp/app.zip" && xcrun notarytool submit "$tmp/app.zip" --keychain-profile "${HIVE_NOTARY_PROFILE:-hive}" --wait && xcrun stapler staple "$out"
fi
rm -rf "$tmp"
echo "$out"
