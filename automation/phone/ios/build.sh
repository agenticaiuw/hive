#!/bin/sh
# Builds target/Hive.ipa (power-user), `build.sh appstore` (clean App Store / TestFlight target/Hive-AppStore.ipa),
# `build.sh appstore-sim` (simulator verify), `build.sh test` (simulator smoke + icon probe), `build.sh resign <ipa>`.
set -e
cd "$(dirname "$0")/../../.."
out=target/HivePhone
id=app.hive.xctrunner; site=${HIVE_OTA_SITE:-https://hive-releases.pages.dev}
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
  mode=${1:-device}; bid_prefix=${2:-$id}; dest=${3:-target/HivePhone/HiveSafari.appex}; sver=${4:-1.0}; sbld=${5:-1}
  rm -rf "$dest" && mkdir -p "$dest"
  cat > "$dest/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${bid_prefix}.safari</string><key>CFBundleExecutable</key><string>HiveSafari</string><key>CFBundleName</key><string>Hive</string><key>CFBundleDisplayName</key><string>Hive</string><key>CFBundlePackageType</key><string>XPC!</string><key>CFBundleVersion</key><string>${sbld}</string><key>CFBundleShortVersionString</key><string>${sver}</string><key>MinimumOSVersion</key><string>18.0</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array><key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.Safari.web-extension</string><key>NSExtensionPrincipalClass</key><string>HiveSafari.Handler</string></dict></dict></plist>
EOF
  cp automation/browser/*.js automation/browser/*.html automation/browser/*.png product-design/web/chat.js product-design/inter.woff2 "$dest/"
  python3 - "$dest" <<'MANIFEST'
import json, sys; from pathlib import Path
m = json.loads(Path('automation/browser/manifest.json').read_text())
m.pop('minimum_chrome_version', None)
m['permissions'] = [p for p in m['permissions'] if p not in ('contextMenus', 'userScripts')]
m['background'] = {'scripts': ['worker.js'], 'type': 'module', 'persistent': False}
Path(sys.argv[1], 'manifest.json').write_text(json.dumps(m, indent=2))
MANIFEST
  sdk=iphoneos; target=arm64-apple-ios18.0; opt=""
  case "$mode" in
    test|appstore-sim) sdk=iphonesimulator; target=arm64-apple-ios18.0-simulator ;;
    appstore) opt="-O" ;;
  esac
  xcrun --sdk "$sdk" swiftc $opt -target "$target" -sdk "$(xcrun --sdk "$sdk" --show-sdk-path)" -parse-as-library -emit-executable -module-name HiveSafari -application-extension -Xlinker -e -Xlinker _NSExtensionMain automation/phone/ios/Safari.swift -o "$dest/HiveSafari"
  codesign -f -s - --timestamp=none "$dest"
}

build_appstore() {
  sim_mode=0; [ "$1" = appstore-sim ] && sim_mode=1
  as_id=${HIVE_APPSTORE_BUNDLE_ID:-app.hive.ios}
  build=${HIVE_APPSTORE_BUILD:-$(git rev-list --count HEAD 2>/dev/null || echo 1)}
  as_ver=${HIVE_APPSTORE_VERSION:-1.0.$build}
  version=$(git log -1 --format=%h --abbrev=12 -- automation/phone/ios automation/browser product-design/web/chat.js cloud/p2p.rs 2>/dev/null || echo dev)
  if [ "$sim_mode" = 1 ]; then
    as_out=target/HiveAppStore-sim; sdk=iphonesimulator; target=arm64-apple-ios18.0-simulator; safari_mode=appstore-sim
  else
    as_out=target/HiveAppStore; sdk=iphoneos; target=arm64-apple-ios18.0; safari_mode=appstore
  fi
  app="$as_out/Payload/Hive.app"
  rm -rf "$as_out" && mkdir -p "$app/PlugIns"
  sdk_path=$(xcrun --sdk "$sdk" --show-sdk-path)
  sdk_ver=$(xcrun --sdk "$sdk" --show-sdk-version)
  sdk_build=$(xcrun --sdk "$sdk" --show-sdk-build-version)
  dev_dir=$(xcode-select -p)
  xcode_plist="$dev_dir/../version.plist"
  xcode_ver=$(plutil -extract CFBundleShortVersionString raw "$xcode_plist" 2>/dev/null || echo 16.0)
  xcode_build=$(plutil -extract ProductBuildVersion raw "$xcode_plist" 2>/dev/null || echo 16A242)
  xcode_num=$(python3 -c 'import sys; p=(sys.argv[1].split(".")+["0"])[:2]; print(f"{int(p[0]):02d}{int(p[1]):02d}")' "$xcode_ver" 2>/dev/null || echo 1600)
  host_build=$(sw_vers -buildVersion 2>/dev/null || echo 24A335)

  proto_file="$as_out/const_protocols.json"
  cat > "$proto_file" <<'PROTOS'
["AppIntent","AppShortcutsProvider","AppEntity","AppEnum","TransientAppEntity","EntityQuery","ForegroundContinuableIntent","OpenIntent","ShowInAppSearchResultsIntent","URLRepresentableIntent","URLRepresentableEntity","URLRepresentableEnum","AssistantIntent","AssistantEntity","AssistantEnum","AppIntentMigration"]
PROTOS
  xcrun --sdk "$sdk" swiftc -O -DHIVE_APPSTORE -parse-as-library -module-name Hive \
    -target "$target" -sdk "$sdk_path" \
    -Xfrontend -emit-const-values-path -Xfrontend "$as_out/App.swiftconstvalues" \
    -Xfrontend -const-gather-protocols-file -Xfrontend "$proto_file" \
    automation/phone/ios/ui/App.swift automation/phone/ios/ui/Pairing.swift \
    -framework UIKit -framework SwiftUI -framework Foundation -framework WebKit \
    -framework AppIntents -framework AVFoundation -framework Speech -framework AudioToolbox \
    -framework UserNotifications -framework CoreText \
    -framework Security -framework CoreFoundation -framework SystemConfiguration \
    -Xlinker -dead_strip \
    -o "$app/Hive"

  cp product-design/inter.woff2 "$app/inter.woff2"
  build_safari "$safari_mode" "$as_id" "$app/PlugIns/HiveSafari.appex" "$as_ver" "$build"

  # Compile AppIcon Assets.car (1024x1024 RGB, zero alpha) so App Store Connect icon validation passes.
  xcassets="$as_out/Assets.xcassets/AppIcon.appiconset"
  mkdir -p "$xcassets"
  sips -z 1024 1024 product-design/icon.png --out "$xcassets/AppIcon-1024.png" >/dev/null
  cat > "$as_out/Assets.xcassets/Contents.json" <<'EOF'
{"info":{"author":"xcode","version":1}}
EOF
  cat > "$xcassets/Contents.json" <<'EOF'
{"images":[{"filename":"AppIcon-1024.png","idiom":"universal","platform":"ios","size":"1024x1024"}],"info":{"author":"xcode","version":1}}
EOF
  actool_plist="$as_out/actool-partial.plist"
  xcrun actool "$as_out/Assets.xcassets" --compile "$app" --platform "$sdk" --minimum-deployment-target 18.0 --app-icon AppIcon --output-partial-info-plist "$actool_plist" --target-device iphone --target-device ipad >/dev/null
  sips -z 120 120 product-design/icon.png --out "$app/AppIcon60x60@2x.png" >/dev/null
  cp product-design/icon.png "$app/AppIcon60x60@3x.png"

  python3 - "$app/Info.plist" "$app/PlugIns/HiveSafari.appex/Info.plist" "$actool_plist" "$as_id" "$as_ver" "$build" "$version" "$sdk" "$sdk_ver" "$sdk_build" "$xcode_num" "$xcode_build" "$host_build" <<'PYPLIST'
import plistlib, sys
from pathlib import Path

app_p, ext_p, act_p, bid, sver, bld, hver, sdk, sdk_ver, sdk_bld, xnum, xbld, host_bld = sys.argv[1:]
dt_meta = {
    "BuildMachineOSBuild": host_bld,
    "DTCompiler": "com.apple.compilers.llvm.clang.1_0",
    "DTPlatformBuild": sdk_bld,
    "DTPlatformName": sdk,
    "DTPlatformVersion": sdk_ver,
    "DTSDKBuild": sdk_bld,
    "DTSDKName": f"{sdk}{sdk_ver}",
    "DTXcode": xnum,
    "DTXcodeBuild": xbld,
}
info = {
    "CFBundleDevelopmentRegion": "en",
    "CFBundleDisplayName": "Hive",
    "CFBundleExecutable": "Hive",
    "CFBundleIconName": "AppIcon",
    "CFBundleIcons": {"CFBundlePrimaryIcon": {"CFBundleIconFiles": ["AppIcon60x60"], "CFBundleIconName": "AppIcon"}},
    "CFBundleIdentifier": bid,
    "CFBundleInfoDictionaryVersion": "6.0",
    "CFBundleName": "Hive",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": sver,
    "CFBundleVersion": str(bld),
    "CFBundleURLTypes": [{"CFBundleTypeRole": "Editor", "CFBundleURLName": bid, "CFBundleURLSchemes": ["hive"]}],
    "HiveEdition": "appstore",
    "HiveVersion": hver,
    "ITSAppUsesNonExemptEncryption": False,
    "LSRequiresIPhoneOS": True,
    "MinimumOSVersion": "18.0",
    "NSAppTransportSecurity": {"NSAllowsLocalNetworking": True},
    "NSCameraUsageDescription": "Hive uses the camera to scan the pairing QR code or attach a photo to a message.",
    "NSPhotoLibraryUsageDescription": "Hive accesses your photo library when you attach photos or screenshots to a message.",
    "NSLocalNetworkUsageDescription": "Hive connects directly to your Hive Server over HTTPS or your local Wi-Fi network.",
    "NSMicrophoneUsageDescription": "Hive listens for the wake word 'hive' when hands-free voice control is enabled.",
    "NSSpeechRecognitionUsageDescription": "Hive recognizes the wake word 'hive' and your spoken commands on-device.",
    "UIDeviceFamily": [1, 2],
    "UILaunchScreen": {},
    "UIRequiredDeviceCapabilities": ["arm64"],
    "UIAppFonts": ["Inter-Regular.ttf", "Inter-Medium.ttf", "Inter-SemiBold.ttf", "Inter-Bold.ttf"],
    "UISupportedInterfaceOrientations": [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
    ],
    "UISupportedInterfaceOrientations~ipad": [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationPortraitUpsideDown",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
    ],
    "UIUserInterfaceStyle": "Dark",
    **dt_meta,
}
if Path(act_p).exists():
    with open(act_p, "rb") as f:
        partial = plistlib.load(f)
    for k, v in partial.items():
        info[k] = v
with open(app_p, "wb") as f:
    plistlib.dump(info, f, fmt=plistlib.FMT_XML)

with open(ext_p, "rb") as f:
    ext_info = plistlib.load(f)
ext_info.update(dt_meta)
with open(ext_p, "wb") as f:
    plistlib.dump(ext_info, f, fmt=plistlib.FMT_XML)
PYPLIST

  # Extract AppIntents metadata AFTER Info.plist exists so Ask Hive / Listen with Hive bind to $as_id in Vocal Shortcuts.
  toolchain="$dev_dir/Toolchains/XcodeDefault.xctoolchain"
  intents_proc="$toolchain/usr/bin/appintentsmetadataprocessor"
  if [ -x "$intents_proc" ] && [ -f "$as_out/App.swiftconstvalues" ]; then
    printf '%s\n' "$PWD/automation/phone/ios/ui/App.swift" > "$as_out/sources.txt"
    printf '%s\n' "$PWD/$as_out/App.swiftconstvalues" > "$as_out/constvals.txt"
    "$intents_proc" --output "$app" --toolchain-dir "$toolchain" --module-name Hive \
      --sdk-root "$sdk_path" --xcode-version "$xcode_build" --platform-family iOS --deployment-target 18.0 \
      --target-triple "$target" --source-file-list "$as_out/sources.txt" --swift-const-vals-list "$as_out/constvals.txt" \
      --deployment-aware-processing --no-app-shortcuts-localization --force --quiet-warnings >/dev/null
    if [ -f "$app/Metadata.appintents/extract.actionsdata" ]; then
      python3 - "$app/Metadata.appintents/extract.actionsdata" "$as_id" <<'PYACT'
import json, sys
from pathlib import Path
p, bid = Path(sys.argv[1]), sys.argv[2]
data = json.loads(p.read_text())
for a in (data.get("actions") or {}).values():
    eb = a.get("effectiveBundleIdentifiers") or []
    if bid not in eb:
        a["effectiveBundleIdentifiers"] = [bid] + [x for x in eb if x != bid]
p.write_text(json.dumps(data, separators=(",", ":")))
PYACT
    fi
  fi

  # Bundle Inter TTF fonts so CoreText renders Inter natively on iOS.
  for ff in automation/desktop/windows/fonts/Inter-*.ttf; do
    [ -f "$ff" ] && cp "$ff" "$app/$(basename "$ff")"
  done
  # Hard App Store hygiene checks: zero XCTest, zero DDI/Developer rpaths, zero loopback VPN or launcher.
  [ ! -e "$app/PlugIns/HiveLoopback.appex" ] || { echo "App Store bundle must not contain HiveLoopback.appex" >&2; exit 1; }
  [ ! -e "$app/PlugIns/HivePhone.xctest" ] || { echo "App Store bundle must not contain HivePhone.xctest" >&2; exit 1; }
  for bin in "$app/Hive" "$app/PlugIns/HiveSafari.appex/HiveSafari"; do
    if otool -L "$bin" | grep -qE 'XCTest|/System/Developer|/Developer/|HiveLoopback|HivePhone|hive_phone_launcher'; then
      echo "Forbidden linkage in $bin" >&2; otool -L "$bin" >&2; exit 1
    fi
    if otool -l "$bin" | grep -qE '/System/Developer|/Developer/'; then
      echo "Forbidden rpath in $bin" >&2; exit 1
    fi
  done
  plutil -lint "$app/Info.plist" >/dev/null
  plutil -lint "$app/PlugIns/HiveSafari.appex/Info.plist" >/dev/null
  [ -f "$app/Assets.car" ] || { echo "Missing compiled Assets.car" >&2; exit 1; }

  # Sign with Apple Distribution + App Store provisioning profiles if supplied; otherwise ad-hoc sign for local verify.
  prof_dir=${HIVE_APPSTORE_PROFILES_DIR:-$as_out/profiles}
  if [ "$sim_mode" = 0 ] && [ -f "$prof_dir/$as_id.mobileprovision" ] && [ -f "$prof_dir/$as_id.safari.mobileprovision" ]; then
    dist_id=${HIVE_IOS_APPSTORE_IDENTITY:-$(security find-identity -v -p codesigning | awk '/Apple Distribution|iPhone Distribution/ { print $2; exit }')}
    [ -n "$dist_id" ] || { echo "Apple Distribution signing identity required when provisioning profiles are supplied" >&2; exit 1; }
    for b in "$app/PlugIns/HiveSafari.appex" "$app"; do
      bid=$(plutil -extract CFBundleIdentifier raw "$b/Info.plist")
      cp "$prof_dir/$bid.mobileprovision" "$b/embedded.mobileprovision"
      python3 - "$prof_dir/$bid.mobileprovision" "$as_out/$bid.entitlements" <<'PYENT'
import plistlib, re, sys
raw = open(sys.argv[1], "rb").read()
m = re.search(rb"<\?xml.*?</plist>", raw, re.S)
assert m, "invalid mobileprovision"
ent = plistlib.loads(m.group(0))["Entitlements"]
# Strip wildcard keychain-access-groups so App Store Connect never raises ITMS-90046.
if "keychain-access-groups" in ent:
    kept = [g for g in ent["keychain-access-groups"] if not g.endswith(".*") and g != "com.apple.token"]
    if kept: ent["keychain-access-groups"] = kept
    else: del ent["keychain-access-groups"]
with open(sys.argv[2], "wb") as f:
    plistlib.dump(ent, f, fmt=plistlib.FMT_XML)
PYENT
      codesign -f -s "$dist_id" --timestamp --generate-entitlement-der --entitlements "$as_out/$bid.entitlements" "$b"
    done
    codesign --verify --deep --strict "$app"
    signed_mode="Apple Distribution ($dist_id)"
  else
    codesign -f -s - --timestamp=none "$app/PlugIns/HiveSafari.appex"
    codesign -f -s - --timestamp=none "$app"
    codesign --verify --deep --strict "$app"
    signed_mode="ad-hoc (supply HIVE_APPSTORE_PROFILES_DIR with $as_id.mobileprovision & $as_id.safari.mobileprovision for App Store Distribution signing)"
  fi

  if [ "$sim_mode" = 1 ]; then
    echo "$app (simulator, $signed_mode)"
    return 0
  fi
  (cd "$as_out" && rm -f ../Hive-AppStore.ipa && zip -qry ../Hive-AppStore.ipa Payload)
  echo "target/Hive-AppStore.ipa ($as_id v$as_ver build $build, $signed_mode)"
  if [ "${HIVE_APPSTORE_UPLOAD:-0}" = 1 ]; then
    [ -n "${ASC_KEY_ID:-}" ] && [ -n "${ASC_ISSUER_ID:-}" ] || { echo "ASC_KEY_ID and ASC_ISSUER_ID required for HIVE_APPSTORE_UPLOAD=1" >&2; exit 1; }
    xcrun altool --upload-app -f target/Hive-AppStore.ipa -t ios --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
  fi
}

build_loopback() {
  dest=target/HivePhone/HiveLoopback.appex; mkdir -p "$dest"
  cat > "$dest/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>app.hive.xctrunner.loopback</string><key>CFBundleExecutable</key><string>HiveLoopback</string><key>CFBundleName</key><string>Hive Loopback</string><key>CFBundlePackageType</key><string>XPC!</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string><key>MinimumOSVersion</key><string>18.0</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array><key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.networkextension.packet-tunnel</string><key>NSExtensionPrincipalClass</key><string>HiveLoopback.PacketTunnelProvider</string></dict></dict></plist>
EOF
  xcrun --sdk iphoneos swiftc -target arm64-apple-ios18.0 -sdk "$(xcrun --sdk iphoneos --show-sdk-path)" -parse-as-library -emit-executable -module-name HiveLoopback -application-extension -Xlinker -e -Xlinker _NSExtensionMain -Xlinker -dead_strip -framework NetworkExtension -framework UIKit -framework Foundation -framework Security -framework SystemConfiguration -lresolv -lc++ automation/phone/ios/Loopback.swift "$archive" -o "$dest/HiveLoopback"
  codesign -f -s - --timestamp=none "$dest"
}

build_launcher() {
  products=${HIVE_IOS_DERIVED_DATA:-$out/derived}/Build/Products/Debug-iphoneos; bin=$out/HiveLauncher; mkdir -p "$out"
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
    rm -rf "$app"/PlugIns/*.dSYM 2>/dev/null || true
    find "$app" -name '*.framework' -o -name '*.xctest' -o -name '*.dylib' | sort -r | xargs -I{} codesign -f -s "$HIVE_IOS_IDENTITY" --timestamp=none {}
    for b in "$app"/PlugIns/*.appex "$app"; do
      [ -d "$b" ] || continue
      bid=$(plutil -extract CFBundleIdentifier raw "$b/Info.plist")
      cp "$out/profiles/$bid.mobileprovision" "$b/embedded.mobileprovision"
      codesign -f -s "$HIVE_IOS_IDENTITY" --timestamp=none --entitlements "$out/profiles/$bid.entitlements" "$b"
    done
    codesign --verify --deep --strict "$app"; mkdir -p target/pages
    cp product-design/icon.png target/pages/icon.png 2>/dev/null || true
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict><key>items</key><array><dict><key>assets</key><array><dict><key>kind</key><string>software-package</string><key>url</key><string>%s/Hive.ipa?b=%s</string></dict><dict><key>kind</key><string>display-image</string><key>url</key><string>%s/icon.png</string></dict><dict><key>kind</key><string>full-size-image</string><key>url</key><string>%s/icon.png</string></dict></array><key>metadata</key><dict><key>bundle-identifier</key><string>%s</string><key>bundle-version</key><string>%s</string><key>kind</key><string>software</string><key>title</key><string>Hive</string></dict></dict></array></dict></plist>\n' "$site" "$bld" "$site" "$site" "$id" "$bld" > target/pages/manifest.plist
    printf '{"version":"%s","build":%s,"install":"itms-services://?action=download-manifest&url=%s/manifest.plist%%3Fb%%3D%s","sidestore_source":"%s/source.json","devices":%s}\n' "$ver" "$bld" "$site" "$bld" "$site" "$(cat "$out/profiles/devices.json")" > target/pages/phone.json
    printf '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Hive for iPhone &amp; iPad</title><style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0e0f12;color:#f3f4f6;font:500 16px/1.5 -apple-system,sans-serif;padding:24px}.c{max-width:360px;width:100%%;background:#15171c;border:1px solid #23262f;border-radius:18px;padding:24px;text-align:center}a.b{display:block;margin-top:16px;padding:12px 18px;border-radius:99px;background:#5b9bf8;color:#07101e;font-weight:600;text-decoration:none}a.s{display:block;margin-top:12px;color:#9ca3af;font-size:13px}</style><div class="c"><h2 style="margin:0 0 6px">Hive for iPhone &amp; iPad</h2><div style="color:#9ca3af;font-size:13px">Build %s (%s)</div><a class="b" href="itms-services://?action=download-manifest&amp;url=%s/manifest.plist%%3Fb%%3D%s">Install / Update Hive</a><a class="s" href="%s/source.json">SideStore source JSON</a></div>\n' "$bld" "$ver" "$site" "$bld" "$site" > target/pages/index.html
  fi
  (cd "$out" && rm -f ../Hive.ipa && zip -qry ../Hive.ipa Payload) && echo target/Hive.ipa
  if [ -d target/pages ]; then
    cp target/Hive.ipa target/pages/ || true
    [ -f target/Hive-Unsigned.ipa ] && cp target/Hive-Unsigned.ipa target/pages/ || true
    usize=$(stat -f%z target/Hive-Unsigned.ipa 2>/dev/null || stat -c%s target/Hive-Unsigned.ipa 2>/dev/null || echo 0)
    udate=$(date -u '+%Y-%m-%dT%H:%M:%SZ')
    printf '{"name":"Hive","identifier":"app.hive.source","subtitle":"Open-source personal agents across your devices","sourceURL":"%s/source.json","apps":[{"name":"Hive","bundleIdentifier":"%s","developerName":"Agentic AI UW","subtitle":"Personal agents across computer, phone, and browser","localizedDescription":"Self-hosted personal agents connected over HTTPS via Cloudflare Edge or your local network. Self-sign with your own free Apple ID via SideStore or AltStore — no device registration required.","tintColor":"#5B9BF8","versions":[{"version":"1.0.%s","date":"%s","localizedDescription":"Build %s (%s)","downloadURL":"%s/latest/Hive-Unsigned.ipa","size":%s,"minOSVersion":"18.0"}]}]}\n' "$site" "$id" "$bld" "$udate" "$bld" "$ver" "$site" "$usize" > target/pages/source.json
  fi
}

if [ "$1" = appstore ] || [ "$1" = appstore-sim ]; then
  build_appstore "$1"; exit 0
fi

ensure_universal() {
  for p in "$1/Info.plist" "$1"/PlugIns/*.appex/Info.plist "$1"/PlugIns/*.xctest/Info.plist "$1"/Frameworks/*.framework/Info.plist; do
    if [ -f "$p" ]; then plutil -replace UIDeviceFamily -json '[1,2]' "$p"; fi
  done
  plutil -replace MinimumOSVersion -string 18.0 "$1/Info.plist"
  plutil -replace UISupportedInterfaceOrientations~ipad -json '["UIInterfaceOrientationPortrait","UIInterfaceOrientationPortraitUpsideDown","UIInterfaceOrientationLandscapeLeft","UIInterfaceOrientationLandscapeRight"]' "$1/Info.plist"
}

if [ "$1" = resign ]; then
  ipa=${2:?usage: build.sh resign <Hive.ipa>}; [ -n "$HIVE_IOS_IDENTITY" ] || { echo "HIVE_IOS_IDENTITY required" >&2; exit 1; }
  rm -rf "$out/Payload" && mkdir -p "$out" && ditto -x -k "$ipa" "$out"
  app=$out/Payload/Hive.app; [ -d "$app" ] || { echo "Missing Hive.app" >&2; exit 1; }
  ensure_universal "$app"
  sign_and_pack "$app" "$(plutil -extract HiveVersion raw "$app/Info.plist" 2>/dev/null || echo dev)" "$(plutil -extract CFBundleVersion raw "$app/Info.plist" 2>/dev/null || echo 1)"; exit 0
fi

write_scheme
project="-project automation/phone/ios/HivePhone.xcodeproj -scheme HivePhone -configuration Debug"
version=$(git log -1 --format=%h --abbrev=12 -- automation/phone/ios automation/browser product-design/web/chat.js cloud/p2p.rs 2>/dev/null || echo dev)
build=$(git rev-list --count HEAD 2>/dev/null || echo 1)

dress() {
  for p in $1/Info.plist $1/PlugIns/*.xctest/Info.plist; do plutil -replace CFBundleIdentifier -string $id $p; done
  for p in $1/Info.plist $1/PlugIns/*.appex/Info.plist; do [ -f "$p" ] && { plutil -replace CFBundleVersion -string $build $p; plutil -replace CFBundleShortVersionString -string "1.0.$build" $p; }; done
  ensure_universal "$1"
  plutil -replace CFBundleDisplayName -string Hive $1/Info.plist; plutil -replace UILaunchScreen -json '{}' $1/Info.plist; plutil -replace HiveVersion -string $version $1/Info.plist
  plutil -replace CFBundleURLTypes -json "[{\"CFBundleTypeRole\":\"Editor\",\"CFBundleURLName\":\"$id\",\"CFBundleURLSchemes\":[\"hive\"]}]" $1/Info.plist
  plutil -replace NSAppTransportSecurity -json '{"NSAllowsLocalNetworking":true}' $1/Info.plist
  plutil -replace UIUserInterfaceStyle -string Dark $1/Info.plist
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

derived=${HIVE_IOS_DERIVED_DATA:-$out/derived}
xcodebuild build-for-testing $project -quiet -destination generic/platform=iOS -derivedDataPath "$derived" CODE_SIGNING_ALLOWED=NO ARCHS=arm64 DEBUG_INFORMATION_FORMAT=dwarf
rm -rf $out/Payload; mkdir -p $out/Payload; app=$out/Payload/Hive.app
ditto "$derived/Build/Products/Debug-iphoneos/HivePhone-Runner.app" $app
[ -f "$archive" ] || CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target/phone-launcher} cargo build --locked --release --target aarch64-apple-ios --manifest-path automation/phone/ios/Cargo.toml
build_launcher; build_loopback; build_safari
exe=$(plutil -extract CFBundleExecutable raw $app/Info.plist)
cp target/HivePhone/HiveLauncher $app/$exe
ditto target/HivePhone/HiveLoopback.appex $app/PlugIns/HiveLoopback.appex
ditto target/HivePhone/HiveSafari.appex $app/PlugIns/HiveSafari.appex
plutil -replace UIFileSharingEnabled -bool true $app/Info.plist
plutil -replace NSLocalNetworkUsageDescription -string "Hive connects to this iPhone's developer services and offers pairing in Developer Mode." $app/Info.plist
plutil -replace NSBonjourServices -json '["_remotepairing._tcp","_remotepairing-pairable-host._tcp"]' $app/Info.plist
plutil -replace NSCameraUsageDescription -string "Hive uses the camera to scan the pairing QR code or attach a photo to a message." $app/Info.plist
plutil -replace NSPhotoLibraryUsageDescription -string "Hive accesses your photo library when you attach photos or screenshots to a message." $app/Info.plist
plutil -replace NSMicrophoneUsageDescription -string "Hive listens for the exact wake word 'hive' when hands-free voice control is enabled." $app/Info.plist
plutil -replace NSSpeechRecognitionUsageDescription -string "Hive recognizes the exact wake word 'hive' and your spoken command on-device." $app/Info.plist
plutil -replace UIBackgroundModes -json '["audio"]' $app/Info.plist
rm -rf $app/Frameworks; ditto "$derived/Build/Products/Debug-iphoneos/HiveApp.framework" $app/Frameworks/HiveApp.framework
if [ -d "$app/Frameworks/HiveApp.framework/Metadata.appintents" ]; then
  rm -rf "$app/Metadata.appintents"
  ditto "$app/Frameworks/HiveApp.framework/Metadata.appintents" "$app/Metadata.appintents"
  python3 - "$app" "$id" <<'PYINTENTS'
import json, sys
from pathlib import Path
app, bid = Path(sys.argv[1]), sys.argv[2]
for meta in (app / "Metadata.appintents", app / "Frameworks/HiveApp.framework/Metadata.appintents"):
    ssu = meta / "root.ssu.yaml"
    if ssu.exists():
        txt = ssu.read_text()
        txt = txt.replace("bundleIdentifier: app.hive.app", f"bundleIdentifier: {bid}")
        txt = txt.replace("    - HiveApp\n", "    - Hive\n")
        ssu.write_text(txt)
    act = meta / "extract.actionsdata"
    if act.exists():
        data = json.loads(act.read_text())
        for a in (data.get("actions") or {}).values():
            eb = a.get("effectiveBundleIdentifiers") or []
            if bid not in eb:
                a["effectiveBundleIdentifiers"] = [bid] + [x for x in eb if x != bid]
        act.write_text(json.dumps(data, separators=(",", ":")))
PYINTENTS
fi
dress $app; echo "From DDI:" $(missing $app) | tee $out/disk-image.txt
sign_and_pack "$app" "$version" "$build"
