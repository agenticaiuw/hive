#!/bin/sh
# Packages Hive Desktop: `package.sh mac [out] [bin] [server]`, `package.sh mac-fast [out] [--notarize|--no-notarize] [--install] [--no-stage]`, `package.sh mac-install [--if-closed] [src] [dest]`, or `package.sh windows [out]`.
# @synthesis: unregister temporary mac/mac-fast build bundles from PlugInKit/LaunchServices and tighten packaging boilerplate under 500 LOC.
set -e
cd "$(dirname "$0")/../.."
inst_app="/Applications/Hive.app"
inst_plist="$inst_app/Contents/Info.plist"
lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
plist_get() { /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null || true; }
team_id() { codesign -dv "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p' | head -n 1; }
abs_path() { case "$1" in /*) printf '%s\n' "$1" ;; *) printf '%s/%s\n' "$PWD" "$1" ;; esac; }
unregister_bundle_safari() {
  for _raw in "$@"; do
    [ -n "$_raw" ] || continue
    _b=$(abs_path "$_raw")
    [ "$_b" != "$inst_app" ] || continue
    /usr/bin/pluginkit -r "$_b/Contents/PlugIns/Safari.appex" >/dev/null 2>&1 || true
    "$lsreg" -u "$_b" >/dev/null 2>&1 || true
  done
}
restore_installed_safari() {
  unregister_bundle_safari "$@"
  [ -d "$inst_app/Contents/PlugIns/Safari.appex" ] || return 0
  "$lsreg" -f "$inst_app" >/dev/null 2>&1 || true
  /usr/bin/pluginkit -a "$inst_app/Contents/PlugIns/Safari.appex" >/dev/null 2>&1 || true
  /usr/bin/pluginkit -e use -i app.hive.mac.safari >/dev/null 2>&1 || true
}
if [ "$1" = "windows" ]; then
  out="${2:-out}"; mkdir -p "$out"; cp target/release/hive.exe "$out/hive-windows.exe"
  if command -v dotnet >/dev/null 2>&1; then
    dist_idx="apps/ui/dist/index.html"
    if [ ! -f "$dist_idx" ]; then [ -d apps/ui/node_modules ] || npm --prefix apps/ui ci; npm --prefix apps/ui run build; fi
    [ -f "$dist_idx" ] || { echo "Missing Svelte 5 dist bundle: $dist_idx" >&2; exit 1; }
    win_n=$(git rev-list --count HEAD 2>/dev/null || echo 0); win_sha=$(git rev-parse --short=12 HEAD 2>/dev/null || echo ""); win_ver="${HIVE_VERSION:-1.0.$win_n}"
    stage=$(mktemp -d); trap 'rm -rf "$stage"' EXIT INT TERM
    dotnet publish apps/windows/HiveIDE.csproj -c Release -r win-x64 --self-contained true \
      -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true \
      -p:Version="$win_ver" -p:InformationalVersion="${win_ver}${win_sha:++$win_sha}" -o "$stage"
    cp target/release/hive.exe "$stage/hive.exe"
    [ -f target/release/hive-server.exe ] && cp target/release/hive-server.exe "$stage/hive-server.exe"
    mkdir -p "$stage/web"; cp -R apps/ui/dist/. "$stage/web/"; cp apps/ui/icon.png apps/ui/inter.woff2 "$stage/web/"
    cp "$stage/HiveIDE.exe" "$out/HiveIDE-Windows.exe"
    win_ps_items="HiveIDE.exe,hive.exe,web"; win_zip_items="HiveIDE.exe hive.exe web"
    [ -f "$stage/hive-server.exe" ] && { win_ps_items="HiveIDE.exe,hive.exe,hive-server.exe,web"; win_zip_items="HiveIDE.exe hive.exe hive-server.exe web"; }
    (cd "$stage" && powershell.exe -NoProfile -Command "Compress-Archive -Path $win_ps_items -DestinationPath Hive-Windows.zip -Force" 2>/dev/null || zip -qr Hive-Windows.zip $win_zip_items)
    [ -f "$stage/Hive-Windows.zip" ] && cp "$stage/Hive-Windows.zip" "$out/Hive-Windows.zip"
  fi
  exit 0
fi
if [ "$1" = "mac-pkg" ]; then
  shift; app=${1:-target/Hive.app}; out=${2:-target/Hive-Autopilot.pkg}
  [ -d "$app" ] || { echo "Missing bundle: $app (run package.sh mac first)" >&2; exit 1; }
  ver=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist" 2>/dev/null || echo "1.0.0")
  stage=$(mktemp -d); trap 'rm -rf "$stage"' EXIT INT TERM
  mkdir -p "$stage/root/Applications" "$stage/root/Library/PrivilegedHelperTools" "$stage/root/Library/LaunchDaemons" "$stage/scripts"
  ditto "$app" "$stage/root/Applications/Hive.app"
  cp "$app/Contents/MacOS/hive" "$stage/root/Library/PrivilegedHelperTools/app.hive.rootd"; chmod 755 "$stage/root/Library/PrivilegedHelperTools/app.hive.rootd"
  app_id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ { print $2; exit }')
  if [ -n "$app_id" ]; then codesign -f -s "$app_id" -i app.hive.rootd --options runtime --timestamp "$stage/root/Library/PrivilegedHelperTools/app.hive.rootd"
  else codesign -f -s - -i app.hive.rootd "$stage/root/Library/PrivilegedHelperTools/app.hive.rootd"; fi
  printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>Label</key><string>app.hive.rootd</string><key>ProgramArguments</key><array><string>/Library/PrivilegedHelperTools/app.hive.rootd</string><string>rootd</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/><key>StandardOutPath</key><string>/var/log/hive-rootd.log</string><key>StandardErrorPath</key><string>/var/log/hive-rootd.log</string></dict></plist>' > "$stage/root/Library/LaunchDaemons/app.hive.rootd.plist"
  printf '%s\n' '#!/bin/sh' 'chown root:wheel /Library/LaunchDaemons/app.hive.rootd.plist /Library/PrivilegedHelperTools/app.hive.rootd' 'chmod 644 /Library/LaunchDaemons/app.hive.rootd.plist' 'launchctl bootout system /Library/LaunchDaemons/app.hive.rootd.plist 2>/dev/null || true' 'launchctl bootstrap system /Library/LaunchDaemons/app.hive.rootd.plist 2>/dev/null || true' 'exit 0' > "$stage/scripts/postinstall"
  chmod 755 "$stage/scripts/postinstall"
  pkg_id=$(security find-identity -v -p basic 2>/dev/null | awk '/Developer ID Installer/ { print $2; exit }')
  raw_pkg="$stage/raw.pkg"
  pkgbuild --root "$stage/root" --scripts "$stage/scripts" --identifier app.hive.mac.pkg --version "$ver" "$raw_pkg"
  if [ -n "$pkg_id" ]; then productsign --sign "$pkg_id" "$raw_pkg" "$out"; else mv "$raw_pkg" "$out"; fi
  echo "$out"; exit 0
fi
if [ "$1" = "mac-install" ]; then
  shift
  if_closed=0
  if [ "${1:-}" = "--if-closed" ]; then if_closed=1; shift; fi
  src=${1:-target/Hive.app}; dest=${2:-/Applications/Hive.app}
  [ -d "$src" ] || { echo "Missing bundle: $src" >&2; exit 1; }
  install_kind="notarized"
  if spctl -a -t exec -vv "$src" >/dev/null 2>&1 && xcrun stapler validate "$src" >/dev/null 2>&1; then
    install_kind="notarized"
  elif [ "${HIVE_ALLOW_UNNOTARIZED:-0}" = "1" ]; then
    install_kind="unnotarized"
  else
    echo "Refusing to install unnotarized or unstapled $src (Safari hides unnotarized extensions). Run package.sh mac or mac-fast first." >&2
    exit 1
  fi
  hive_pids() { pgrep -a -x HiveIDE 2>/dev/null || true; }
  hive_open=0
  if [ -n "$(hive_pids)" ]; then hive_open=1; fi
  if [ "$hive_open" = "1" ] && [ "${HIVE_APPROVE_RESTART:-0}" != "1" ]; then
    echo "Hive.app is currently open; refusing to restart while the owner is using it. Wait until Hive is closed (use --if-closed) or get explicit owner approval and pass HIVE_APPROVE_RESTART=1." >&2
    exit 2
  fi
  # Never interrupt an active voice dictation mid-sentence: wait cleanly while ~/.config/hive/dictating exists.
  for _ in $(seq 1 45); do [ -f "$HOME/.config/hive/dictating" ] || break; sleep 1; done
  # Stop the existing HiveIDE cleanly BEFORE swapping the bundle and launching the new one.
  # macOS pgrep supports `-a` (include ancestors when launched via Install Update), whereas macOS pkill does NOT accept `-a` — use kill with pgrep -a PIDs.
  if [ "$hive_open" = "1" ]; then
    pids=$(hive_pids)
    [ -n "$pids" ] && kill -TERM $pids 2>/dev/null || true
    for _ in $(seq 1 40); do [ -z "$(hive_pids)" ] && break; sleep 0.1; done
    pids=$(hive_pids)
    [ -n "$pids" ] && kill -KILL $pids 2>/dev/null || true
    for _ in $(seq 1 20); do [ -z "$(hive_pids)" ] && break; sleep 0.1; done
  fi
  if [ -n "$(hive_pids)" ]; then
    echo "Refusing to swap $dest while HiveIDE is still running (replacing an active bundle breaks macOS TCC mic/screen permissions)." >&2
    exit 3
  fi
  staged="${dest%/*}/.Hive.app.staging.$$"
  rm -rf "$staged"; ditto --noqtn "$src" "$staged"
  if [ -d "$dest" ]; then
    swift -e 'import Foundation; let fm = FileManager.default; _ = try fm.replaceItemAt(URL(fileURLWithPath: CommandLine.arguments[1]), withItemAt: URL(fileURLWithPath: CommandLine.arguments[2]), backupItemName: nil, options: [.usingNewMetadataOnly])' "$dest" "$staged"
  else
    mv "$staged" "$dest"
  fi
  for old in "${dest}.new" /tmp/Hive.app.old.* "$src"; do [ -d "$old" ] && unregister_bundle_safari "$old"; done
  rm -rf "${dest}.new" "${dest%/*}/.Hive.app."* /tmp/Hive.app.old.* 2>/dev/null || true
  case "$src" in "$HOME/.config/hive/pending-update"*) rm -rf "$HOME/.config/hive/pending-update" 2>/dev/null || true ;; esac
  if [ "$dest" = "$inst_app" ] && [ -d "$HOME/.config/hive/pending-update/Hive.app" ]; then
    python3 - "$HOME/.config/hive/pending-update/Hive.app/Contents/Info.plist" "$dest/Contents/Info.plist" <<'PY' >/dev/null 2>&1 && rm -rf "$HOME/.config/hive/pending-update" 2>/dev/null || true
import plistlib, sys
rd = lambda p: plistlib.load(open(p, 'rb'))
vt = lambda v: tuple(int(x) for x in str(v or '').split('.') if x.isdigit())
p, d = rd(sys.argv[1]), rd(sys.argv[2])
pv, dv = vt(p.get('CFBundleShortVersionString') or p.get('CFBundleVersion')), vt(d.get('CFBundleShortVersionString') or d.get('CFBundleVersion'))
ps, ds = str(p.get('HiveGitSha') or '').lower(), str(d.get('HiveGitSha') or '').lower()
sys.exit(0 if (not pv or not dv or pv <= dv or (ps and ds and ps == ds)) else 1)
PY
  fi
  if [ "$dest" = "$inst_app" ]; then
    mkdir -p "$HOME/.config/hive"
    printf 'ver=%s\nsha=%s\ninstalled_at=%s\n' "$(plist_get "$dest/Contents/Info.plist" CFBundleShortVersionString)" "$(plist_get "$dest/Contents/Info.plist" HiveGitSha)" "$(date +%s)" > "$HOME/.config/hive/last-install-meta" 2>/dev/null || true
    "$lsreg" -f "$dest" >/dev/null 2>&1 || true
    expected_appex="$dest/Contents/PlugIns/Safari.appex"
    /usr/bin/pluginkit -m -v -i app.hive.mac.safari 2>/dev/null | awk '{ if (match($0, /\t\/.*\.appex[[:space:]]*$/)) { p = substr($0, RSTART + 1, RLENGTH - 1); sub(/[[:space:]]+$/, "", p); print p } else if (match($0, /[[:space:]]\/.*\.appex[[:space:]]*$/)) { p = substr($0, RSTART + 1, RLENGTH - 1); sub(/[[:space:]]+$/, "", p); print p } }' | while IFS= read -r stale_appex; do
      [ -n "$stale_appex" ] && [ "$stale_appex" != "$expected_appex" ] && /usr/bin/pluginkit -r "$stale_appex" >/dev/null 2>&1 || true
    done
    if [ -d "$expected_appex" ]; then
      /usr/bin/pluginkit -a "$expected_appex" >/dev/null 2>&1 || true
      /usr/bin/pluginkit -e use -i app.hive.mac.safari >/dev/null 2>&1 || true
    fi
    # Dedupe duplicate Hive.app entries in Dock recent-apps via defaults export/import so cfprefsd flushes cleanly.
    python3 - <<'PY' >/dev/null 2>&1 || true
import os, plistlib, subprocess, tempfile
d = plistlib.loads(subprocess.check_output(["defaults", "export", "com.apple.dock", "-"]))
rec = d.get("recent-apps")
if isinstance(rec, list):
    seen, out = False, []
    for item in reversed(rec):
        td = (item or {}).get("tile-data") or {}
        if td.get("bundle-identifier") == "app.hive.mac" or "/Hive.app" in ((td.get("file-data") or {}).get("_CFURLString", "")):
            if seen: continue
            seen = True
        out.append(item)
    if len(out) != len(rec):
        d["recent-apps"] = list(reversed(out))
        tmp = tempfile.NamedTemporaryFile(delete=False, suffix=".plist"); plistlib.dump(d, tmp); tmp.close()
        subprocess.run(["defaults", "import", "com.apple.dock", tmp.name], check=True); os.unlink(tmp.name); subprocess.run(["killall", "Dock"], check=False)
PY
    if [ "${HIVE_APPROVE_RESTART:-0}" = "1" ]; then
      open "$dest"
    elif [ "$if_closed" != "1" ]; then
      open -g "$dest" --args --background
    fi
    if launchctl list app.hive.daemon >/dev/null 2>&1; then
      (sleep 1; launchctl kickstart -k "gui/$(id -u)/app.hive.daemon" >/dev/null 2>&1 || true) >/dev/null 2>&1 </dev/null &
    elif [ -x "$dest/Contents/MacOS/hive" ]; then
      nohup "$dest/Contents/MacOS/hive" daemon --background >/dev/null 2>&1 &
    fi
    for _ in 1 2 3 4 5 6; do curl -sf --max-time 1 http://127.0.0.1:8793/health >/dev/null 2>&1 && break; sleep 0.5; done
    if [ -n "${ANTIGRAVITY_LS_ADDRESS:-}" ] && [ -n "${ANTIGRAVITY_CSRF_TOKEN:-}" ]; then
      curl -sf --max-time 3 -H "Content-Type: application/json" -H "x-codeium-csrf-token: ${ANTIGRAVITY_CSRF_TOKEN}" -d '{"serverName":"hive_hive"}' "http://${ANTIGRAVITY_LS_ADDRESS}/exa.language_server_pb.LanguageServerService/RefreshMcpServers" >/dev/null 2>&1 || true
    fi
  fi
  echo "Installed $install_kind $dest"
  exit 0
fi
fast_mode=0; do_notarize=1; do_install=0; do_stage=1; bin=""; server=""
if [ "$1" = "mac-fast" ]; then
  fast_mode=1; shift; out=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --notarize) do_notarize=1 ;; --no-notarize) do_notarize=0 ;; --install) do_install=1 ;; --no-stage) do_stage=0 ;;
      --*) echo "Unknown mac-fast flag: $1" >&2; exit 1 ;;
      *) [ -z "$out" ] && out="$1" || { echo "Unexpected mac-fast argument: $1" >&2; exit 1; } ;;
    esac; shift
  done; out="${out:-target/Hive.app}"
else
  [ "$1" = "mac" ] && shift; out=${1:-target/Hive.app}; bin=${2:-target/release/hive}; server=${3:-target/release/hive-server}
  if [ -n "$CI" ] || [ "${HIVE_SKIP_NOTARIZE:-0}" = "1" ]; then do_notarize=0; fi
fi
t_start=$(date +%s); host_arch=$(uname -m); inst_sha=$(plist_get "$inst_plist" HiveGitSha)
has_changes_since() {
  base_sha="$1"; shift
  [ -n "$base_sha" ] && git cat-file -e "${base_sha}^{commit}" 2>/dev/null || return 0
  ! git diff --quiet "$base_sha" -- "$@" 2>/dev/null || [ -n "$(git status --porcelain -- "$@" 2>/dev/null)" ]
}
bin_matches_arch() {
  [ -f "$1" ] || return 1
  if command -v lipo >/dev/null 2>&1; then lipo -archs "$1" 2>/dev/null | tr ' ' '\n' | grep -qx "$2"
  else file "$1" 2>/dev/null | grep -q "$2"; fi
}
hash_stream() {
  if command -v shasum >/dev/null 2>&1; then shasum -a 256 | awk '{print $1}'
  elif command -v sha256sum >/dev/null 2>&1; then sha256sum | awk '{print $1}'
  else cksum | awk '{print $1":"$2}'; fi
}
hash_files() { { for f in "$@"; do [ -f "$f" ] || continue; printf '%s\n' "$f"; hash_stream < "$f"; done; } | hash_stream; }
ensure_web_dist() {
  dist_idx="apps/ui/dist/index.html"; need_web_build=0
  if [ ! -f "$dist_idx" ] || [ -n "$(find apps/ui/src apps/ui/index.html apps/ui/package.json apps/ui/vite.config.ts -type f -newer "$dist_idx" 2>/dev/null | head -n 1)" ]; then need_web_build=1; fi
  if [ "$need_web_build" = "1" ]; then [ -d apps/ui/node_modules ] || npm --prefix apps/ui ci; npm --prefix apps/ui run build; fi
  [ -f "$dist_idx" ] || { echo "Missing Svelte 5 dist bundle: $dist_idx" >&2; exit 1; }
}
rust_input_hash() {
  hash_files \
    Cargo.toml Cargo.lock harness/cli/Cargo.toml harness/phone/Cargo.toml contracts/protocol/Cargo.toml contracts/rules/Cargo.toml system/server/Cargo.toml contracts/schemas/Cargo.toml \
    $(find harness/cli harness/phone -maxdepth 1 -name '*.rs' 2>/dev/null | sort) \
    $(find harness/cli/cli harness/cli/mac_ctl harness/cli/app_gen harness/cli/harness contracts/protocol contracts/rules system/server contracts/schemas/src -name '*.rs' 2>/dev/null | sort) \
    $(find system/prompts -type f 2>/dev/null | sort) \
    $(find apps/ui/web -maxdepth 1 \( -name '*.html' -o -name '*.js' -o -name '*.css' \) 2>/dev/null | sort) \
    $(find apps/ui/src -type f 2>/dev/null | sort) \
    apps/ui/index.html apps/ui/package.json apps/ui/vite.config.ts \
    apps/ui/icon.png apps/ui/inter.woff2 apps/ui/tokens.json
}
bundle_sign_hash() {
  bdir="$1"
  {
    printf 'notarize-v2\n'
    for rel in Contents/Info.plist Contents/MacOS/HiveIDE Contents/MacOS/hive Contents/MacOS/hive-server Contents/PlugIns/Safari.appex/Contents/Info.plist Contents/PlugIns/Safari.appex/Contents/MacOS/HiveSafari; do
      [ -f "$bdir/$rel" ] || continue
      printf '%s\n' "$rel"
      hash_stream < "$bdir/$rel"
    done
    for rdir in "$bdir/Contents/PlugIns/Safari.appex/Contents/Resources" "$bdir/Contents/Resources/web"; do
      [ -d "$rdir" ] || continue
      find "$rdir" -type f | sort | while IFS= read -r rf; do
        printf '%s\n' "${rf#"$bdir/"}"
        hash_stream < "$rf"
      done
    done
  } | hash_stream
}
emit_phase() {
  [ "$fast_mode" = "1" ] && printf '[phase %s] %s\n' "$1" "$2"
  return 0
}
rust_status="provided"; safari_status="rebuilt"; swift_status="rebuilt"; notarize_status="skipped"
rust_stamp="target/release/.hive-rust-inputs.sha256"
ensure_web_dist
if [ "$fast_mode" = "1" ]; then
  emit_phase "1/4" "Checking Rust binaries…"
  if bin_matches_arch "$inst_app/Contents/MacOS/hive" "$host_arch" && bin_matches_arch "$inst_app/Contents/MacOS/hive-server" "$host_arch" \
    && ! has_changes_since "$inst_sha" 'harness' 'system' 'contracts' 'Cargo.toml' 'Cargo.lock' 'apps/ui/src' 'apps/ui/index.html' 'apps/ui/package.json' 'apps/ui/vite.config.ts'; then
    bin="$inst_app/Contents/MacOS/hive"; server="$inst_app/Contents/MacOS/hive-server"; rust_status="reused"
    emit_phase "1/4" "Rust binaries reused from installed Hive.app"
  else
    cur_rust_hash=$(rust_input_hash)
    prev_rust_hash=$(cat "$rust_stamp" 2>/dev/null || true)
    if [ -n "$cur_rust_hash" ] && [ "$cur_rust_hash" = "$prev_rust_hash" ] \
      && bin_matches_arch "target/release/hive" "$host_arch" && bin_matches_arch "target/release/hive-server" "$host_arch"; then
      bin="target/release/hive"; server="target/release/hive-server"; rust_status="cached"
      emit_phase "1/4" "Rust binaries unchanged (content hash cache hit)"
    else
      t_r=$(date +%s)
      emit_phase "1/4" "Building Rust binaries (hive, hive-server)…"
      cargo build --release -p hive -p hive-server
      bin="target/release/hive"; server="target/release/hive-server"; rust_status="rebuilt"
      mkdir -p target/release && printf '%s\n' "$cur_rust_hash" > "$rust_stamp"
      emit_phase "1/4" "Rust binaries built in $(( $(date +%s) - t_r ))s"
    fi
  fi
fi
new="$out.new"; ext="$out.new/Contents/PlugIns/Safari.appex"; pending_app="$HOME/.config/hive/pending-update/Hive.app"; out_abs=$(abs_path "$out"); tmp=$(mktemp -d)
need_safari_restore=1
cleanup_build() {
  rm -rf "$tmp"
  if [ "${need_safari_restore:-0}" = "1" ] && [ "$out_abs" != "$inst_app" ]; then restore_installed_safari "$new" "$out" "$out.old" "$pending_app"; fi
}
trap cleanup_build EXIT INT TERM
base_n=$(git rev-list --count HEAD 2>/dev/null || echo 0)
inst_n=$(plist_get "$inst_plist" CFBundleShortVersionString | sed 's/.*\.//')
case "$inst_n" in ''|*[!0-9]*) inst_n=0 ;; esac
if [ "$base_n" -le "$inst_n" ] 2>/dev/null && { [ "$fast_mode" = "1" ] || [ -n "$(git status --porcelain 2>/dev/null)" ]; }; then base_n=$((inst_n + 1)); fi
ver="${HIVE_VERSION:-1.0.$base_n}"
sha=$(git rev-parse --short=12 HEAD 2>/dev/null || echo "")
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
if [ -n "$CI" ] && [ "$fast_mode" != "1" ]; then
  for a in arm64 x86_64; do swiftc -O -parse-as-library -target $a-apple-macos14 apps/mac/*.swift -o "$tmp/ide-$a"; done
  lipo -create -output "$new/Contents/MacOS/HiveIDE" "$tmp/ide-arm64" "$tmp/ide-x86_64"
elif [ "$fast_mode" = "1" ]; then
  t_sw=$(date +%s)
  swift_cache="target/swift-build/$host_arch"
  swift_files=$(find apps/mac -maxdepth 1 -name '*.swift' | sort)
  swift_ver=$(swiftc --version 2>/dev/null | head -n 1 || echo "unknown")
  swift_sdk=$(xcrun --show-sdk-version 2>/dev/null || echo "unknown")
  swift_key=$(printf '%s|%s|%s|%s\n%s\n' "$swift_ver" "$swift_sdk" "$host_arch-apple-macos14" "-O -parse-as-library" "$swift_files" | hash_stream)
  swift_src_hash=$( { printf '%s\n' "$swift_key"; hash_files $swift_files; } | hash_stream )
  prev_swift_key=$(cat "$swift_cache/cache.key" 2>/dev/null || true)
  prev_swift_src=$(cat "$swift_cache/binary.stamp" 2>/dev/null || true)
  if [ -n "$swift_src_hash" ] && [ "$swift_src_hash" = "$prev_swift_src" ] && [ -x "$swift_cache/HiveIDE" ]; then
    cp "$swift_cache/HiveIDE" "$new/Contents/MacOS/HiveIDE"
    swift_status="cached"
    emit_phase "2/4" "Swift UI unchanged (cache hit)"
  else
    if [ "$swift_key" != "$prev_swift_key" ]; then rm -rf "$swift_cache"; fi
    mkdir -p "$swift_cache"
    printf '%s\n' "$swift_key" > "$swift_cache/cache.key"
    python3 - "$swift_cache" "$PWD" $swift_files <<'PYMAP'
import json, pathlib, sys
cache, root, files = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3:]
m = {"": {"swift-dependencies": str((root / cache / "master.swiftdeps").resolve())}}
for rel in files:
    stem = pathlib.Path(rel).stem
    m[str((root / rel).resolve())] = {"object": str((root / cache / f"{stem}.o").resolve()), "swift-dependencies": str((root / cache / f"{stem}.swiftdeps").resolve())}
(cache / "output-file-map.json").write_text(json.dumps(m, indent=2) + "\n", "utf-8")
PYMAP
    ncpu=$(sysctl -n hw.ncpu 2>/dev/null || echo 4)
    emit_phase "2/4" "Building Swift UI (incremental)…"
    if swiftc -O -parse-as-library -incremental -enable-batch-mode -num-threads "$ncpu" -module-name HiveIDE \
      -output-file-map "$swift_cache/output-file-map.json" -target "$host_arch-apple-macos14" \
      $(printf '%s\n' "$swift_files" | while IFS= read -r sf; do printf '%s ' "$PWD/$sf"; done) \
      -o "$swift_cache/HiveIDE"; then
      swift_status="incremental"
    else
      emit_phase "2/4" "Incremental Swift build failed; running clean fallback…"
      rm -rf "$swift_cache" && mkdir -p "$swift_cache"
      printf '%s\n' "$swift_key" > "$swift_cache/cache.key"
      swiftc -O -parse-as-library -target "$host_arch-apple-macos14" apps/mac/*.swift -o "$swift_cache/HiveIDE"
      swift_status="rebuilt"
    fi
    cp "$swift_cache/HiveIDE" "$new/Contents/MacOS/HiveIDE"
    printf '%s\n' "$swift_src_hash" > "$swift_cache/binary.stamp"
    emit_phase "2/4" "Swift UI built ($swift_status) in $(( $(date +%s) - t_sw ))s"
  fi
else
  swiftc -O -parse-as-library -target "$host_arch-apple-macos14" apps/mac/*.swift -o "$new/Contents/MacOS/HiveIDE"
fi
plist app.hive.mac HiveIDE APPL "<key>HiveGitSha</key><string>$sha</string>"'<key>CFBundleIconFile</key><string>Hive</string><key>ATSApplicationFontsPath</key><string>Fonts</string><key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict><key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>Hive</string><key>CFBundleURLSchemes</key><array><string>hive</string></array></dict></array><key>NSCalendarsUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSCalendarsFullAccessUsageDescription</key><string>Hive reads and updates Apple Calendar directly.</string><key>NSRemindersUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSRemindersFullAccessUsageDescription</key><string>Hive reads and updates Apple Reminders directly.</string><key>NSMicrophoneUsageDescription</key><string>Hive allows installed local voice add-ons to capture microphone input.</string><key>NSSpeechRecognitionUsageDescription</key><string>Hive listens on-device for the wake word "Hive" when hands-free Quick Bar is enabled.</string><key>NSAppleEventsUsageDescription</key><string>Hive focuses the exact browser tab or app window when you click a rescue alert.</string>' >"$new/Contents/Info.plist"
icon=apps/ui/icon.png
if [ "$fast_mode" = "1" ] && [ -f "$inst_app/Contents/Resources/Hive.icns" ] && ! has_changes_since "$inst_sha" "$icon"; then
  cp "$inst_app/Contents/Resources/Hive.icns" "$new/Contents/Resources/Hive.icns"
else
  mkdir "$tmp/Hive.iconset"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}.png" >/dev/null
    [ $s -lt 512 ] && sips -z $((s * 2)) $((s * 2)) "$icon" --out "$tmp/Hive.iconset/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$tmp/Hive.iconset" -o "$new/Contents/Resources/Hive.icns"
fi
cp apps/ui/inter.woff2 "$new/Contents/Resources/"
mkdir -p "$new/Contents/Resources/web"
cp -R apps/ui/dist/. "$new/Contents/Resources/web/"
cp apps/ui/icon.png apps/ui/inter.woff2 "$new/Contents/Resources/web/"
mkdir -p "$new/Contents/Resources/Fonts"
cp apps/windows/fonts/Inter-*.ttf "$new/Contents/Resources/Fonts/" 2>/dev/null || true
mkdir -p "$new/Contents/Resources/browser-ext"
cp -R harness/browser/. apps/ui/inter.woff2 "$ext/Contents/Resources/" && rm -f "$ext/Contents/Resources/browser.test.cjs" "$ext/Contents/Resources/chat.test.cjs" "$ext/Contents/Resources/upload-guard.test.cjs" "$ext/Contents/Resources/SPECS.md"
python3 -c 'import json,pathlib,re,sys; p=pathlib.Path(sys.argv[1]); m=re.search(r"^\d+\.\d+\.(\d+)",sys.argv[2]); n=max(3,int(m.group(1)) if m else int(sys.argv[3] or 0)); d=json.loads(p.read_text("utf-8")); d["version"]=f"2.0.{n}"; p.write_text(json.dumps(d,indent=2)+"\n","utf-8")' "$ext/Contents/Resources/manifest.json" "$ver" "$base_n"
cp -R "$ext/Contents/Resources/." "$new/Contents/Resources/browser-ext/"
plist app.hive.mac.safari HiveSafari XPC! '<key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.Safari.web-extension</string></dict>' >"$ext/Contents/Info.plist"
echo 'import Foundation' >"$tmp/Safari.swift"
if [ "$fast_mode" = "1" ]; then
  swiftc -O -parse-as-library -application-extension -module-name HiveSafari -target "$host_arch-apple-macos13" "$tmp/Safari.swift" -Xlinker -e -Xlinker _NSExtensionMain -o "$ext/Contents/MacOS/HiveSafari"
else
  for a in arm64 x86_64; do swiftc -O -parse-as-library -application-extension -module-name HiveSafari -target $a-apple-macos13 "$tmp/Safari.swift" -Xlinker -e -Xlinker _NSExtensionMain -o "$tmp/$a"; done
  lipo -create -output "$ext/Contents/MacOS/HiveSafari" "$tmp/arm64" "$tmp/x86_64"
fi
printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>com.apple.security.app-sandbox</key><true/></dict></plist>' >"$tmp/sandbox.plist"
printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/><key>com.apple.security.personal-information.calendars</key><true/><key>com.apple.security.automation.apple-events</key><true/></dict></plist>' >"$tmp/app.plist"
pick_signing_id() {
  it=$([ -d "$inst_app" ] && team_id "$inst_app" || true)
  if [ -n "$it" ] && [ "$it" != "not set" ]; then
    m=$(security find-identity -v -p codesigning 2>/dev/null | awk -v t="($it)" '/Developer ID Application/ && index($0, t) { print $2; exit }')
    [ -n "$m" ] && { printf '%s\n' "$m"; return; }
  fi
  security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ { print $2; exit }'
}
id=$(pick_signing_id)
sign() { if [ -n "$id" ]; then codesign -f -s "$id" -o runtime --timestamp "$@" || { [ -z "$CI" ] && codesign -f -s "$id" -o runtime --timestamp=none "$@"; }; else codesign -f -s - "$@"; fi; }
emit_phase "3/4" "Packaging & signing Safari extension…"
sign --entitlements "$tmp/app.plist" "$new/Contents/MacOS/hive"; sign "$new/Contents/MacOS/hive-server"
sign --entitlements "$tmp/sandbox.plist" "$ext"
sign --entitlements "$tmp/app.plist" "$new"
notarize_status="skipped"
notary_stamp="${out%/*}/.hive-notarized-bundle.sha256"
[ "$notary_stamp" = "/.hive-notarized-bundle.sha256" ] && notary_stamp="target/.hive-notarized-bundle.sha256"
if [ "$do_notarize" = "1" ]; then
  if [ -z "$id" ] || ! xcrun notarytool history --keychain-profile "${HIVE_NOTARY_PROFILE:-hive}" >/dev/null 2>&1; then
    if [ "$fast_mode" = "1" ]; then
      rm -rf "$new" "$tmp"
      echo "Notarization required for mac-fast (Safari hides unnotarized extensions). Configure Developer ID + notarytool profile '${HIVE_NOTARY_PROFILE:-hive}' or pass --no-notarize for local dev testing only." >&2
      exit 1
    fi
  else
    cur_bundle_hash=$(bundle_sign_hash "$new")
    prev_bundle_hash=$(cat "$notary_stamp" 2>/dev/null || true)
    # Only reuse notarization when the exact signed bundle (HiveIDE, hive, hive-server, Safari.appex, Info.plist) matches an already-notarized & stapled bundle.
    if [ "$fast_mode" = "1" ] && [ -n "$cur_bundle_hash" ] && [ "$cur_bundle_hash" = "$prev_bundle_hash" ] \
      && [ -d "$out" ] && xcrun stapler validate "$out" >/dev/null 2>&1 && spctl -a -t exec -vv "$out" >/dev/null 2>&1; then
      rm -rf "$new" && ditto --noqtn "$out" "$new"
      notarize_status="notarized"
      emit_phase "4/4" "Notarization reused (exact signed bundle already notarized & stapled)"
    else
      t_n=$(date +%s)
      emit_phase "4/4" "Notarizing & stapling with Apple…"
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
      mkdir -p "$(dirname "$notary_stamp")" && printf '%s\n' "$cur_bundle_hash" > "$notary_stamp"
      notarize_status="notarized"
      emit_phase "4/4" "Notarized & stapled in $(( $(date +%s) - t_n ))s"
    fi
  fi
fi
[ -e "$out" ] && mv "$out" "$out.old"; mv "$new" "$out"; rm -rf "$out.old"
xattr -dr com.apple.quarantine "$out" 2>/dev/null || true
stage_status="no"
if [ "$fast_mode" = "1" ] && [ "$do_stage" = "1" ]; then
  if [ "$notarize_status" = "notarized" ]; then
    pending_tmp="${pending_app%/*}/.Hive.app.tmp.$$"
    mkdir -p "${pending_app%/*}"; rm -rf "$pending_tmp" "$pending_app"
    ditto --noqtn "$out" "$pending_tmp" && mv "$pending_tmp" "$pending_app"
    stage_status="yes"
  else
    echo "Skipping pending-update staging because bundle is unnotarized (--no-notarize)." >&2
  fi
fi
if [ "$out_abs" != "$inst_app" ]; then restore_installed_safari "$new" "$out" "$out.old" "$pending_app"; fi
need_safari_restore=0
elapsed=$(( $(date +%s) - t_start ))
[ "$fast_mode" = "1" ] && echo "Built $out in ${elapsed}s (ver=$ver, sha=$sha, rust=$rust_status, swift=$swift_status, safari=$safari_status, staged=$stage_status, notarized=$notarize_status)" || echo "$out"
if [ "$fast_mode" = "1" ] && [ "$do_install" = "1" ]; then
  install_src="$out"; [ "$stage_status" = "yes" ] && install_src="$pending_app"
  sh apps/mac/package.sh mac-install "$install_src"
fi
