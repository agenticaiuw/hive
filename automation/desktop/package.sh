#!/bin/sh
# Packages Hive Desktop: `package.sh mac [out] [bin] [server]` (Hive.app + Safari.appex) or `package.sh windows [out]`.
set -e
cd "$(dirname "$0")/../.."
if [ "$1" = "windows" ]; then
  mkdir -p "${2:-out}" && cp target/release/hive.exe "${2:-out}/hive-windows.exe"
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
  for a in arm64 x86_64; do swiftc -O -parse-as-library -target $a-apple-macos14 product-design/desktop/HiveIDE.swift -o "$tmp/ide-$a"; done
  lipo -create -output "$new/Contents/MacOS/HiveIDE" "$tmp/ide-arm64" "$tmp/ide-x86_64"
else
  swiftc -O -parse-as-library -target "$(uname -m)-apple-macos14" product-design/desktop/HiveIDE.swift -o "$new/Contents/MacOS/HiveIDE"
fi
plist app.hive.mac HiveIDE APPL '<key>CFBundleIconFile</key><string>Hive</string><key>NSCalendarsUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSCalendarsFullAccessUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSRemindersUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSRemindersFullAccessUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string>' >"$new/Contents/Info.plist"
icon=product-design/icon.png
mkdir "$tmp/Hive.iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}.png" >/dev/null
  [ $s -lt 512 ] && sips -z $((s * 2)) $((s * 2)) "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$tmp/Hive.iconset" -o "$new/Contents/Resources/Hive.icns"
cp -R automation/browser/. product-design/browser/. "$ext/Contents/Resources/" && rm -f "$ext/Contents/Resources/browser.test.cjs" "$ext/Contents/Resources/SPECS.md"
plist app.hive.mac.safari HiveSafari XPC! '<key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.Safari.web-extension</string></dict>' >"$ext/Contents/Info.plist"
echo 'import Foundation' >"$tmp/Safari.swift"
for a in arm64 x86_64; do swiftc -O -parse-as-library -application-extension -module-name HiveSafari -target $a-apple-macos13 "$tmp/Safari.swift" -Xlinker -e -Xlinker _NSExtensionMain -o "$tmp/$a"; done
lipo -create -output "$ext/Contents/MacOS/HiveSafari" "$tmp/arm64" "$tmp/x86_64"
printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>com.apple.security.app-sandbox</key><true/></dict></plist>' >"$tmp/sandbox.plist"
id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ { print $2; exit }')
sign() { if [ -n "$id" ]; then codesign -f -s "$id" -o runtime --timestamp "$@" || { [ -z "$CI" ] && codesign -f -s "$id" -o runtime --timestamp=none "$@"; }; else codesign -f -s - "$@"; fi; }
sign "$new/Contents/MacOS/hive"; sign "$new/Contents/MacOS/hive-server"; sign --entitlements "$tmp/sandbox.plist" "$ext"; sign "$new"
rm -rf "$tmp" "$out.old"; [ -e "$out" ] && mv "$out" "$out.old"; mv "$new" "$out"; rm -rf "$out.old"
echo "$out"
