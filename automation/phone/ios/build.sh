#!/bin/sh
# Builds target/Hive.ipa (or `build.sh test` for simulator smoke + icon probe, `build.sh resign <ipa>` for UDID re-sign).
set -e
cd "$(dirname "$0")/../../.."
lib=target/libhive_p2p.xcframework; out=target/HivePhone
id=app.hive.xctrunner; site=https://agenticaiuw.github.io/hive
archive=${CARGO_TARGET_DIR:-target/phone-launcher}/aarch64-apple-ios/release/libhive_phone_launcher.a

write_scheme() {
  mkdir -p automation/phone/ios/HivePhone.xcodeproj/xcshareddata/xcschemes
  cat > automation/phone/ios/HivePhone.xcodeproj/xcshareddata/xcschemes/HivePhone.xcscheme <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<Scheme LastUpgradeVersion="1600" version="1.7">
  <BuildAction parallelizeBuildables="YES" buildImplicitDependencies="YES"><BuildActionEntries><BuildActionEntry buildForTesting="YES" buildForRunning="NO" buildForProfiling="NO" buildForArchiving="NO" buildForAnalyzing="NO"><BuildableReference BuildableIdentifier="primary" BlueprintIdentifier="A50000000000000000000001" BuildableName="HivePhone.xctest" BlueprintName="HivePhone" ReferencedContainer="container:HivePhone.xcodeproj"/></BuildActionEntry></BuildActionEntries></BuildAction>
  <TestAction buildConfiguration="Debug" selectedDebuggerIdentifier="" selectedLauncherIdentifier="Xcode.IDEFoundation.Launcher.PosixSpawn" shouldUseLaunchSchemeArgsEnv="YES"><Testables><TestableReference skipped="NO"><BuildableReference BuildableIdentifier="primary" BlueprintIdentifier="A50000000000000000000001" BuildableName="HivePhone.xctest" BlueprintName="HivePhone" ReferencedContainer="container:HivePhone.xcodeproj"/></TestableReference></Testables></TestAction>
  <LaunchAction buildConfiguration="Debug" launchStyle="0" useCustomWorkingDirectory="NO" ignoresPersistentStateOnLaunch="NO" debugDocumentVersioning="YES"/>
</Scheme>
EOF
}

write_entitlements() {
  cat > "$1" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.developer.networking.networkextension</key><array><string>packet-tunnel-provider</string></array></dict></plist>
EOF
}

build_safari() {
  dest=target/HivePhone/HiveSafari.appex; mkdir -p "$dest"
  if [ ! -f automation/browser/p2p/hive_p2p_bg.wasm ]; then
    cloud/p2p-wasm/build.sh
  fi
  cat > "$dest/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>app.hive.xctrunner.safari</string><key>CFBundleExecutable</key><string>HiveSafari</string><key>CFBundleName</key><string>Hive for Safari</string><key>CFBundlePackageType</key><string>XPC!</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string><key>MinimumOSVersion</key><string>18.0</string><key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.Safari.web-extension</string><key>NSExtensionPrincipalClass</key><string>HiveSafari.Handler</string></dict></dict></plist>
EOF
  cp automation/browser/*.js automation/browser/*.html automation/browser/icon.png product-design/web/chat.js product-design/inter.woff2 "$dest/"
  rm -rf "$dest/p2p" && cp -R automation/browser/p2p "$dest/p2p"
  python3 - "$dest" <<'MANIFEST'
import json, sys; from pathlib import Path
m = json.loads(Path('automation/browser/manifest.json').read_text())
m.pop('minimum_chrome_version', None)
m['permissions'] = [p for p in m['permissions'] if p not in ('contextMenus', 'offscreen', 'userScripts')]
m['background'] = {'scripts': ['worker.js'], 'type': 'module', 'persistent': False}
Path(sys.argv[1], 'manifest.json').write_text(json.dumps(m, indent=2))
MANIFEST
  sdk=iphoneos; target=arm64-apple-ios18.0
  [ "${1:-}" = test ] && { sdk=iphonesimulator; target=arm64-apple-ios18.0-simulator; }
  xcrun --sdk "$sdk" swiftc -target "$target" -sdk "$(xcrun --sdk "$sdk" --show-sdk-path)" -parse-as-library -emit-executable -module-name HiveSafari -application-extension -Xlinker -e -Xlinker _NSExtensionMain automation/phone/ios/Safari.swift -o "$dest/HiveSafari"
  codesign -f -s - --timestamp=none "$dest"
}

build_loopback() {
  dest=target/HivePhone/HiveLoopback.appex; mkdir -p "$dest"
  cat > "$dest/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>app.hive.xctrunner.loopback</string><key>CFBundleExecutable</key><string>HiveLoopback</string><key>CFBundleName</key><string>Hive Loopback</string><key>CFBundlePackageType</key><string>XPC!</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string><key>MinimumOSVersion</key><string>18.0</string><key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.networkextension.packet-tunnel</string><key>NSExtensionPrincipalClass</key><string>HiveLoopback.PacketTunnelProvider</string></dict></dict></plist>
EOF
  xcrun --sdk iphoneos swiftc -target arm64-apple-ios18.0 -sdk "$(xcrun --sdk iphoneos --show-sdk-path)" -parse-as-library -emit-executable -module-name HiveLoopback -application-extension -Xlinker -e -Xlinker _NSExtensionMain -Xlinker -dead_strip -framework NetworkExtension -framework UIKit -framework Foundation -framework Security -framework SystemConfiguration -lresolv -lc++ automation/phone/ios/Loopback.swift "$archive" -o "$dest/HiveLoopback"
  codesign -f -s - --timestamp=none "$dest"
}

build_launcher() {
  products=$out/derived/Build/Products/Debug-iphoneos; bin=$out/HiveLauncher; mkdir -p "$out"
  xcrun --sdk iphoneos clang -arch arm64 -miphoneos-version-min=18.0 -fobjc-arc -fmodules -F "$products" -framework HiveApp -framework UIKit -framework Foundation -framework CoreFoundation -framework NetworkExtension -framework Security -framework SystemConfiguration -lresolv -lc++ -Wl,-rpath,@executable_path/Frameworks -Wl,-rpath,/System/Developer/Library/Frameworks -Wl,-rpath,/System/Developer/Library/PrivateFrameworks -Wl,-rpath,/System/Developer/usr/lib -Wl,-rpath,/Developer/Library/Frameworks -Wl,-rpath,/Developer/Library/PrivateFrameworks -Wl,-rpath,/Developer/usr/lib automation/phone/ios/Main.m "$archive" -o "$bin"
  otool -L "$bin" "$products/HiveApp.framework/HiveApp" | grep -q XCTest && { echo "Launcher links XCTest" >&2; exit 1; } || true
}

sign_and_pack() {
  app=$1; ver=$2; bld=$3; rm -rf target/pages
  # Emit an unsigned Hive-Unsigned.ipa alongside the signed build so unlimited users can self-sign with their own
  # free Apple ID (SideStore / AltStore / Sideloadly / Hive Desktop idevice) with zero developer UDID cap.
  if [ -n "$HIVE_IOS_IDENTITY" ]; then
    uout="$out/UnsignedWrap"
    rm -rf "$uout" && mkdir -p "$uout/Payload" && ditto "$app" "$uout/Payload/Hive.app"
    find "$uout/Payload/Hive.app" \( -name 'embedded.mobileprovision' -o -name '_CodeSignature' \) -exec rm -rf {} + 2>/dev/null || true
    (cd "$uout" && rm -f ../../Hive-Unsigned.ipa && zip -qry ../../Hive-Unsigned.ipa Payload) && rm -rf "$uout"
    echo target/Hive-Unsigned.ipa
  fi
  if [ -n "$HIVE_IOS_IDENTITY" ]; then
    find "$app" -name '*.framework' -o -name '*.xctest' -o -name '*.dylib' | sort -r | xargs -I{} codesign -f -s "$HIVE_IOS_IDENTITY" --timestamp=none {}
    for b in "$app"/PlugIns/*.appex "$app"; do
      [ -d "$b" ] || continue
      bid=$(plutil -extract CFBundleIdentifier raw "$b/Info.plist")
      cp "$out/profiles/$bid.mobileprovision" "$b/embedded.mobileprovision"
      codesign -f -s "$HIVE_IOS_IDENTITY" --timestamp=none --entitlements "$out/profiles/$bid.entitlements" "$b"
    done
    codesign --verify --deep --strict "$app"; mkdir -p target/pages
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict><key>items</key><array><dict><key>assets</key><array><dict><key>kind</key><string>software-package</string><key>url</key><string>%s/Hive.ipa</string></dict></array><key>metadata</key><dict><key>bundle-identifier</key><string>%s</string><key>bundle-version</key><string>%s</string><key>kind</key><string>software</string><key>title</key><string>Hive</string></dict></dict></array></dict></plist>\n' "$site" "$id" "$bld" > target/pages/manifest.plist
    printf '{"version":"%s","build":%s,"install":"itms-services://?action=download-manifest&url=%s/manifest.plist","sidestore_source":"%s/source.json","devices":%s}\n' "$ver" "$bld" "$site" "$site" "$(cat "$out/profiles/devices.json")" > target/pages/phone.json
    printf '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Hive for iPhone</title><style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#14110f;color:#f6f1e6;font:500 16px/1.5 -apple-system,sans-serif;padding:24px}.c{max-width:360px;width:100%%;background:#1c1916;border:1px solid #2d2924;border-radius:18px;padding:24px;text-align:center}a.b{display:block;margin-top:16px;padding:12px 18px;border-radius:99px;background:#f0b43a;color:#1d1404;font-weight:600;text-decoration:none}a.s{display:block;margin-top:12px;color:#b5ada2;font-size:13px}</style><div class="c"><h2 style="margin:0 0 6px">Hive for iPhone</h2><div style="color:#b5ada2;font-size:13px">Build %s (%s)</div><a class="b" href="itms-services://?action=download-manifest&amp;url=%s/manifest.plist">Install / Update Hive</a><a class="s" href="%s/source.json">SideStore source JSON</a></div>\n' "$bld" "$ver" "$site" "$site" > target/pages/index.html
  fi
  (cd "$out" && rm -f ../Hive.ipa && zip -qry ../Hive.ipa Payload) && echo target/Hive.ipa
  if [ -d target/pages ]; then
    cp target/Hive.ipa target/pages/ || true
    [ -f target/Hive-Unsigned.ipa ] && cp target/Hive-Unsigned.ipa target/pages/ || true
    usize=$(stat -f%z target/Hive-Unsigned.ipa 2>/dev/null || stat -c%s target/Hive-Unsigned.ipa 2>/dev/null || echo 0)
    udate=$(date -u '+%Y-%m-%dT%H:%M:%SZ')
    printf '{"name":"Hive","identifier":"app.hive.source","subtitle":"Open-source personal agents across your devices","sourceURL":"%s/source.json","apps":[{"name":"Hive","bundleIdentifier":"%s","developerName":"Agentic AI UW","subtitle":"Personal agents across computer, phone, and browser","localizedDescription":"Self-hosted personal agents connected over peer-to-peer Iroh QUIC. Self-sign with your own free Apple ID via SideStore or AltStore — no device registration required.","tintColor":"#E5A93B","versions":[{"version":"1.0.%s","date":"%s","localizedDescription":"Build %s (%s)","downloadURL":"https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Unsigned.ipa","size":%s,"minOSVersion":"18.0"}]}]}\n' "$site" "$id" "$bld" "$udate" "$bld" "$ver" "$usize" > target/pages/source.json
  fi
}

if [ "$1" = resign ]; then
  ipa=${2:?usage: build.sh resign <Hive.ipa>}; [ -n "$HIVE_IOS_IDENTITY" ] || { echo "HIVE_IOS_IDENTITY required" >&2; exit 1; }
  rm -rf "$out/Payload" && mkdir -p "$out" && ditto -x -k "$ipa" "$out"
  app=$out/Payload/Hive.app; [ -d "$app" ] || { echo "Missing Hive.app" >&2; exit 1; }
  sign_and_pack "$app" "$(plutil -extract HiveVersion raw "$app/Info.plist" 2>/dev/null || echo dev)" "$(plutil -extract CFBundleVersion raw "$app/Info.plist" 2>/dev/null || echo 1)"; exit 0
fi

if [ ! -d "$lib" ]; then
  p2p_target=${CARGO_TARGET_DIR:-target/ios-p2p}
  for t in aarch64-apple-ios aarch64-apple-ios-sim; do
    IPHONEOS_DEPLOYMENT_TARGET=18.0 CARGO_TARGET_DIR="$p2p_target" cargo build --release --target "$t" --manifest-path automation/phone/ios/p2p/Cargo.toml
  done
  xcodebuild -create-xcframework \
    -library "$p2p_target/aarch64-apple-ios/release/libhive_p2p.a" -headers automation/phone/ios/p2p/include \
    -library "$p2p_target/aarch64-apple-ios-sim/release/libhive_p2p.a" -headers automation/phone/ios/p2p/include \
    -output "$lib"
fi
write_scheme
project="-project automation/phone/ios/HivePhone.xcodeproj -scheme HivePhone -configuration Debug"
version=$(git log -1 --format=%h --abbrev=12 -- automation/phone/ios automation/browser product-design/web/chat.js cloud/p2p.rs cloud/p2p-wasm 2>/dev/null || echo dev)
build=$(git rev-list --count HEAD 2>/dev/null || echo 1)

dress() {
  for p in $1/Info.plist $1/PlugIns/*.xctest/Info.plist; do plutil -replace CFBundleIdentifier -string $id $p; done
  for p in $1/Info.plist $1/PlugIns/*.appex/Info.plist; do [ -f "$p" ] && { plutil -replace CFBundleVersion -string $build $p; plutil -replace CFBundleShortVersionString -string 1.0 $p; }; done
  plutil -replace CFBundleDisplayName -string Hive $1/Info.plist; plutil -replace UILaunchScreen -json '{}' $1/Info.plist; plutil -replace HiveVersion -string $version $1/Info.plist
  sips -z 120 120 product-design/icon.png --out $1/AppIcon60x60@2x.png >/dev/null; cp product-design/icon.png $1/AppIcon60x60@3x.png
  plutil -replace CFBundleIcons -json '{"CFBundlePrimaryIcon":{"CFBundleIconFiles":["AppIcon60x60"]}}' $1/Info.plist
  find $1 -name '*.framework' -o -name '*.xctest' -o -name '*.dylib' | sort -r | xargs -I{} codesign -f -s - --timestamp=none {} 2>/dev/null
  [ -d "$1/PlugIns/HiveSafari.appex" ] && codesign -f -s - --timestamp=none "$1/PlugIns/HiveSafari.appex"
  if [ -d "$1/PlugIns/HiveLoopback.appex" ]; then
    ent="$out/loopback.entitlements"; write_entitlements "$ent"
    codesign -f -s - --timestamp=none --entitlements "$ent" $1/PlugIns/HiveLoopback.appex
    codesign -f -s - --timestamp=none --entitlements "$ent" $1
  else codesign -f -s - --timestamp=none $1; fi
}

missing() {
  find $1 -type f | while read -r f; do otool -L "$f" 2>/dev/null | awk '/@rpath\// { sub("@rpath/", "", $1); split($1, p, "/"); print p[1] }'; done | sort -u | while read -r l; do [ -e "$1/Frameworks/$l" ] || echo "$l"; done
}

if [ "$1" = test ]; then
  sim=$(xcrun simctl list devices available | awk -F '[()]' '/iPhone/ { print $2; exit }')
  xcrun simctl boot "$sim" 2>/dev/null & boot_pid=$!
  rm -rf $out/smoke.xcresult $out/probe; mkdir -p $out/probe
  docs() { echo "$(xcrun simctl get_app_container "$sim" $id data 2>/dev/null)/Documents"; }
  xcodebuild build-for-testing $project -quiet -destination "generic/platform=iOS Simulator" -derivedDataPath $out/sim ARCHS=arm64
  wait $boot_pid 2>/dev/null || true
  products=$out/sim/Build/Products/Debug-iphonesimulator; smoke=$products/HivePhone-Runner.app
  ditto $products/HiveApp.framework $smoke/Frameworks/HiveApp.framework
  plutil -replace UILaunchScreen -json '{}' $smoke/Info.plist; codesign -f -s - --timestamp=none $smoke
  TEST_RUNNER_HIVE_SMOKE=1 xcodebuild test-without-building $project -destination "id=$sim" -derivedDataPath $out/sim -resultBundlePath $out/smoke.xcresult -only-testing:HivePhone/HivePhone/testSmoke ARCHS=arm64 || failed=1
  cp "$(docs)"/probe-smoke* $out/probe/ 2>/dev/null || true
  app=$out/icon/Hive.app; rm -rf $out/icon; mkdir -p $out/icon; ditto $smoke $app
  build_safari test; ditto target/HivePhone/HiveSafari.appex $app/PlugIns/HiveSafari.appex
  dev=$(xcrun --sdk iphonesimulator --show-sdk-platform-path)/Developer
  for round in 1 2 3; do for l in $(missing $app); do src=$(find "$dev/Library" "$dev/usr/lib" -maxdepth 2 -name "$l" 2>/dev/null | head -1); [ -n "$src" ] && ditto "$src" "$app/Frameworks/$l"; done; done
  exe=$(plutil -extract CFBundleExecutable raw $app/Info.plist)
  xcrun --sdk iphonesimulator clang -arch arm64 -mios-simulator-version-min=18.0 -fobjc-arc -fmodules -F $products -framework HiveApp -framework UIKit -framework Foundation -framework CoreFoundation -Wl,-rpath,@executable_path/Frameworks automation/phone/ios/Main.m -o $app/$exe
  otool -L $app/$exe | grep -q XCTest && { echo "Launcher links XCTest" >&2; exit 1; }
  dress $app; xcrun simctl uninstall "$sim" $id 2>/dev/null || true; xcrun simctl install "$sim" $app
  launch() { SIMCTL_CHILD_HIVE_PROBE=1 xcrun simctl launch --stdout=$PWD/$out/probe/stdout-$1.txt --stderr=$PWD/$out/probe/stderr-$1.txt "$sim" $id >> $out/probe/host.txt 2>&1 || true; }
  launch 1; docs_dir=$(docs); reopened=0
  for t in $(seq 1 180); do
    sleep 1
    case $t in 5|12|22|28|38) xcrun simctl io "$sim" screenshot $out/probe/host-$t.png >/dev/null 2>&1 || true ;; esac
    if [ "$reopened" = 0 ] && grep -q '"step":"home screen after forty-five seconds"' "$docs_dir/probe-icon.log" 2>/dev/null; then sleep 2; launch 2; reopened=1; fi
    grep -q '"step":"done"' "$docs_dir/probe-icon.log" 2>/dev/null && break
  done
  cp "$docs_dir"/probe-icon* $out/probe/ 2>/dev/null || true
  python3 - "$out/probe/probe-icon.log" <<'PYPROBE' || failed=1
import json, sys
states = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
assert any(s.get("step") == "done" and s.get("taps", 0) >= 3 and not s.get("calls") for s in states)
assert any(s.get("step") == "Settings in front (an agent's action)" and s.get("app") == "background" for s in states)
assert any(s.get("step") == "home screen after forty-five seconds" and s.get("app") == "background" for s in states)
PYPROBE
  exit ${failed:-0}
fi

xcodebuild build-for-testing $project -quiet -destination generic/platform=iOS -derivedDataPath $out/derived CODE_SIGNING_ALLOWED=NO ARCHS=arm64 DEBUG_INFORMATION_FORMAT=dwarf
rm -rf $out/Payload; mkdir -p $out/Payload; app=$out/Payload/Hive.app
ditto $out/derived/Build/Products/Debug-iphoneos/HivePhone-Runner.app $app
[ -f "$archive" ] || CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target/phone-launcher} cargo build --locked --release --target aarch64-apple-ios --manifest-path automation/phone/ios/Cargo.toml
build_launcher; build_loopback; build_safari
exe=$(plutil -extract CFBundleExecutable raw $app/Info.plist)
cp target/HivePhone/HiveLauncher $app/$exe
ditto target/HivePhone/HiveLoopback.appex $app/PlugIns/HiveLoopback.appex
ditto target/HivePhone/HiveSafari.appex $app/PlugIns/HiveSafari.appex
plutil -replace UIFileSharingEnabled -bool true $app/Info.plist
plutil -replace NSLocalNetworkUsageDescription -string "Hive connects to this iPhone's developer services and offers pairing in Developer Mode." $app/Info.plist
plutil -replace NSBonjourServices -json '["_remotepairing._tcp","_remotepairing-pairable-host._tcp"]' $app/Info.plist
plutil -replace NSMicrophoneUsageDescription -string "Hive listens for the exact wake word 'hive' when hands-free voice control is enabled." $app/Info.plist
plutil -replace NSSpeechRecognitionUsageDescription -string "Hive recognizes the exact wake word 'hive' and your spoken command on-device." $app/Info.plist
plutil -replace UIBackgroundModes -json '["audio"]' $app/Info.plist
rm -rf $app/Frameworks; ditto $out/derived/Build/Products/Debug-iphoneos/HiveApp.framework $app/Frameworks/HiveApp.framework
dress $app; echo "From DDI:" $(missing $app) | tee $out/disk-image.txt
sign_and_pack "$app" "$version" "$build"
