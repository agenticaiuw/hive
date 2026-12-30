#!/bin/sh
# Packages Hive Server: `package.sh mac [out] [bin]` (Hive Server.app) or `package.sh windows [out]`.
set -e
cd "$(dirname "$0")/../.."
if [ "$1" = "windows" ]; then
  mkdir -p "${2:-out}" && cp target/release/hive-server.exe "${2:-out}/hive-server-windows.exe"
  exit 0
fi
[ "$1" = "mac" ] && shift
out=${1:-target/Hive Server.app}; bin=${2:-target/release/hive-server}
new="$out.new"; tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT INT TERM; ver="1.0.$(git rev-list --count HEAD 2>/dev/null || echo 0)"
rm -rf "$new"; mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources"
cp "$bin" "$new/Contents/MacOS/hive-server"
for a in arm64 x86_64; do swiftc -O -parse-as-library -target $a-apple-macos13 system/server/ServerApp.swift -o "$tmp/$a"; done
lipo -create -output "$new/Contents/MacOS/Hive Server" "$tmp/arm64" "$tmp/x86_64"
cat >"$new/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>app.hive.server</string><key>CFBundleExecutable</key><string>Hive Server</string><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleName</key><string>Hive Server</string><key>CFBundleDisplayName</key><string>Hive Server</string><key>LSMinimumSystemVersion</key><string>13.0</string>
<key>CFBundleShortVersionString</key><string>$ver</string><key>CFBundleVersion</key><string>$ver</string>
<key>CFBundleIconFile</key><string>Hive</string><key>NSHighResolutionCapable</key><true/>
<key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict></plist>
EOF
icon=product-design/icon.png
mkdir "$tmp/Hive.iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}.png" >/dev/null
  [ $s -lt 512 ] && sips -z $((s * 2)) $((s * 2)) "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$tmp/Hive.iconset" -o "$new/Contents/Resources/Hive.icns"
id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ { print $2; exit }')
sign() { if [ -n "$id" ]; then codesign -f -s "$id" -o runtime --timestamp "$@"; else codesign -f -s - "$@"; fi; }
sign "$new/Contents/MacOS/hive-server"; sign "$new"
rm -rf "$tmp" "$out.old"; [ -e "$out" ] && mv "$out" "$out.old"; mv "$new" "$out"; rm -rf "$out.old"
echo "$out"
