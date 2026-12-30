//! Apple Silicon macOS CI verification, universal binary signing/notarization, and iOS IPA build pipeline.

use crate::config::Config;
use crate::exec::run_cmd_captured;
use crate::upload::upload_out_dir;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub(crate) fn execute_mac_job(
    cfg: &Config,
    stage: &Path,
    sha: &str,
    run_mode: &str,
    changed_files: &[String],
    phase: &Arc<Mutex<String>>,
    log_buf: &Arc<Mutex<String>>,
) -> Result<(String, Vec<String>), String> {
    // Share warm Cargo target dir and Xcode DerivedData on disk without modifying /Applications/Hive.app.
    let target_dir = std::env::var("HIVE_CI_CARGO_TARGET_DIR")
        .unwrap_or_else(|_| cfg.repo_dir.join("target").to_string_lossy().to_string());
    let _ = fs::create_dir_all(&target_dir);
    let ios_derived = std::env::var("HIVE_IOS_DERIVED_DATA")
        .unwrap_or_else(|_| Path::new(&target_dir).join("HivePhone/derived").to_string_lossy().to_string());
    let _ = fs::create_dir_all(&ios_derived);
    let envs = [
        ("CARGO_TARGET_DIR", target_dir.as_str()),
        ("HIVE_IOS_DERIVED_DATA", ios_derived.as_str()),
        ("CARGO_INCREMENTAL", "0"),
        ("LANG", "en_US.UTF-8"),
        ("LC_ALL", "en_US.UTF-8"),
    ];

    *phase.lock().unwrap() = "mac-verify".into();
    if run_mode == "phone" {
        run_cmd_captured(
            "bash",
            &[
                "-c",
                "scripts/cargo-locked.sh test -p hive-phone && scripts/cargo-locked.sh test --manifest-path harness/phone/ios/Cargo.toml",
            ],
            stage,
            &envs,
            log_buf,
        )?;
    } else {
        run_cmd_captured(
            "bash",
            &[
                "-c",
                "scripts/cargo-locked.sh clippy --workspace --all-targets -- -D dead_code && scripts/cargo-locked.sh test --workspace && scripts/cargo-locked.sh test --manifest-path harness/phone/ios/Cargo.toml && bash apps/mac/chat.test.sh && swiftc -parse-as-library -target $(uname -m)-apple-macos13 -typecheck apps/mac/server/ServerApp.swift",
            ],
            stage,
            &envs,
            log_buf,
        )?;
    }

    if run_mode != "release" && run_mode != "phone" {
        return Ok(("Mac CI checks passed".into(), Vec::new()));
    }

    let out = stage.join("out");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let worker_url = cfg.worker_url.trim_end_matches('/');
    let notary_profile = std::env::var("HIVE_NOTARY_PROFILE").unwrap_or_else(|_| "hive".into());

    if run_mode == "release" {
        *phase.lock().unwrap() = "mac-universal-build".into();
        let build_script = mac_release_build_script(&target_dir, &notary_profile);
        run_cmd_captured("bash", &["-c", &build_script], stage, &envs, log_buf)?;
    }

    let touches_phone = run_mode == "phone"
        || std::env::var("HIVE_BUILD_PHONE").is_ok_and(|v| v == "1")
        || changed_files.is_empty()
        || changed_files.iter().any(|f| {
            f.starts_with("apps/ios/")
                || f == "harness/phone/provision.rs"
                || f.starts_with("harness/browser/")
                || f == "apps/ui/icon.png"
        });

    let mut ios_updated = false;
    if touches_phone {
        *phase.lock().unwrap() = "ios-build".into();
        let phone_script = format!(
            r#"set -euo pipefail
mkdir -p target/HivePhone/profiles
ios_id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Apple Development|iPhone Developer/ {{ print $2; exit }}')
if [ -n "$ios_id" ] && [ -n "${{ASC_KEY_P8:-}}" ] && [ -n "${{ASC_KEY_ID:-}}" ] && [ -n "${{ASC_ISSUER_ID:-}}" ]; then
  HIVE_IOS_IDENTITY="$ios_id" CARGO_TARGET_DIR="{td}/provision" scripts/cargo-locked.sh run --locked --release -q -p hive-phone --bin hive-provision -- target/HivePhone/profiles app.hive.xctrunner app.hive.xctrunner.loopback app.hive.xctrunner.safari
elif [ -n "$ios_id" ]; then
  python3 - <<'PYPROF'
import glob, os, plistlib, re, subprocess
out = "target/HivePhone/profiles"
os.makedirs(out, exist_ok=True)
devices = set()
for bid in ("app.hive.xctrunner", "app.hive.xctrunner.loopback", "app.hive.xctrunner.safari"):
    best = None
    for p in sorted(glob.glob(os.path.expanduser("~/Library/Developer/Xcode/UserData/Provisioning Profiles/*.mobileprovision")), key=os.path.getmtime, reverse=True):
        raw = subprocess.run(["security", "cms", "-D", "-i", p], capture_output=True).stdout
        m = re.search(rb"<\?xml.*?</plist>", raw, re.S)
        if not m: continue
        doc = plistlib.loads(m.group(0))
        ent = doc.get("Entitlements", {{}})
        app_id = ent.get("application-identifier", "")
        if app_id.endswith("." + bid):
            best = (p, ent, doc.get("ProvisionedDevices", []))
            break
    if best:
        p, ent, devs = best
        open(f"{{out}}/{{bid}}.mobileprovision", "wb").write(open(p, "rb").read())
        with open(f"{{out}}/{{bid}}.entitlements", "wb") as f:
            plistlib.dump(ent, f, fmt=plistlib.FMT_XML)
        for d in devs:
            devices.add(d.replace("-", "").upper())
import hashlib, json
listed = [hashlib.sha256(d.encode()).hexdigest() for d in sorted(devices)]
open(f"{{out}}/devices.json", "w").write(json.dumps(listed))
PYPROF
fi
CARGO_TARGET_DIR="{td}/phone-launcher" scripts/cargo-locked.sh build --locked --release --target aarch64-apple-ios --manifest-path harness/phone/ios/Cargo.toml
export CARGO_TARGET_DIR="{td}/phone-launcher" HIVE_OTA_SITE="{wurl}"
[ -f target/HivePhone/profiles/app.hive.xctrunner.mobileprovision ] && export HIVE_IOS_IDENTITY="$ios_id" || true
apps/ios/build.sh
[ -f target/Hive.ipa ] && cp target/Hive.ipa out/Hive.ipa || true
[ -f target/Hive-Unsigned.ipa ] && cp target/Hive-Unsigned.ipa out/Hive-Unsigned.ipa || true
if [ -d target/pages ]; then
  for f in manifest.plist phone.json source.json icon.png index.html; do
    [ -f "target/pages/$f" ] && cp "target/pages/$f" "out/$f" || true
  done
fi
printf '%s\n' "{sha}" > out/phone-version
"#,
            td = target_dir,
            wurl = worker_url,
            sha = sha
        );
        run_cmd_captured("bash", &["-c", &phone_script], stage, &envs, log_buf)?;
        ios_updated = true;
    }

    *phase.lock().unwrap() = "upload-r2".into();
    let uploaded = upload_out_dir(cfg, sha, &out, ios_updated, true, run_mode == "release", log_buf)?;
    Ok((format!("Mac verify + {run_mode} uploaded {} artifact(s)", uploaded.len()), uploaded))
}

// @synthesis: extract mac_release_build_script and add EXIT trap unregistering temporary CI bundles while re-asserting canonical /Applications/Hive.app Safari extension.
pub(crate) fn mac_release_build_script(target_dir: &str, notary_profile: &str) -> String {
    format!(
        r#"set -euo pipefail
lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
restore_mac_safari_ext() {{
  for b in "$PWD/out/Hive.app" "$PWD/out/Hive.app.new" "$PWD/out/dmg/Hive.app"; do
    /usr/bin/pluginkit -r "$b/Contents/PlugIns/Safari.appex" >/dev/null 2>&1 || true
    "$lsreg" -u "$b" >/dev/null 2>&1 || true
  done
  if [ -d "/Applications/Hive.app/Contents/PlugIns/Safari.appex" ]; then
    "$lsreg" -f "/Applications/Hive.app" >/dev/null 2>&1 || true
    /usr/bin/pluginkit -a "/Applications/Hive.app/Contents/PlugIns/Safari.appex" >/dev/null 2>&1 || true
    /usr/bin/pluginkit -e use -i app.hive.mac.safari >/dev/null 2>&1 || true
  fi
}}
trap restore_mac_safari_ext EXIT INT TERM
scripts/cargo-locked.sh build --release -p hive -p hive-server --target aarch64-apple-darwin
scripts/cargo-locked.sh build --release -p hive -p hive-server --target x86_64-apple-darwin
mkdir -p out
for p in hive hive-server; do
  lipo -create -output "out/$p-macos" "{td}/aarch64-apple-darwin/release/$p" "{td}/x86_64-apple-darwin/release/$p"
done
id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ {{ print $2; exit }}')
[ -n "$id" ] || {{ echo "Missing Developer ID Application certificate"; exit 1; }}
CI=1 HIVE_SKIP_NOTARIZE=1 apps/mac/package.sh mac out/Hive.app out/hive-macos out/hive-server-macos
ditto -c -k --keepParent out/Hive.app out/app.zip
codesign -f -s "$id" -o runtime --timestamp out/hive-server-macos
system/server/package.sh mac "out/Hive Server.app" out/hive-server-macos
mkdir -p out/s && cp -R out/hive-server-macos "out/Hive Server.app" out/s/ && ditto -c -k out/s out/server.zip
notarize() {{
  local attempt rc=1 kf=""
  if [ -n "${{HIVE_NOTARY_KEY_PATH:-}}" ] && [ -f "${{HIVE_NOTARY_KEY_PATH}}" ] && [ -n "${{ASC_KEY_ID:-}}" ] && [ -n "${{ASC_ISSUER_ID:-}}" ]; then kf="${{HIVE_NOTARY_KEY_PATH}}"
  elif [ -n "${{ASC_KEY_P8:-}}" ] && [ -n "${{ASC_KEY_ID:-}}" ] && [ -n "${{ASC_ISSUER_ID:-}}" ]; then if [ -f "${{ASC_KEY_P8}}" ]; then kf="${{ASC_KEY_P8}}"; else kf="out/.notary-key.p8"; printf '%s\n' "${{ASC_KEY_P8}}" > "$kf" && chmod 600 "$kf"; fi; fi
  for attempt in 1 2 3; do
    rc=0
    if [ -n "$kf" ]; then xcrun notarytool submit "$1" --key "$kf" --key-id "${{ASC_KEY_ID}}" --issuer "${{ASC_ISSUER_ID}}" --wait >"$2" 2>&1 || rc=$?
    else xcrun notarytool submit "$1" --keychain-profile "{np}" --wait >"$2" 2>&1 || rc=$?; if [ "$rc" -ne 0 ] && grep -q "No Keychain password item found" "$2" && [ -f "$HOME/Library/Keychains/login.keychain-db" ]; then rc=0; xcrun notarytool submit "$1" --keychain-profile "{np}" --keychain "$HOME/Library/Keychains/login.keychain-db" --wait >"$2" 2>&1 || rc=$?; fi; fi
    cat "$2"
    if [ "$rc" -eq 0 ] && grep -q "status: Accepted" "$2"; then rm -f out/.notary-key.p8; return 0; fi
    grep -q "No Keychain password item found" "$2" && echo "Hint: screen-locked Data Protection Keychain hides profile '{np}'; store in login.keychain-db or set HIVE_NOTARY_KEY_PATH+ASC_KEY_ID+ASC_ISSUER_ID." >&2 || true
    [ "$attempt" -lt 3 ] && sleep 10
  done
  rm -f out/.notary-key.p8; return 1
}}
staple_retry() {{ for a in 1 2 3 4; do xcrun stapler staple "$1" && return 0; [ "$a" -lt 4 ] && sleep 5; done; return 1; }}
notarize out/app.zip out/notary-app.log & p1=$!
notarize out/server.zip out/notary-server.log & p2=$!
wait "$p1"
wait "$p2"
staple_retry out/Hive.app
ditto -c -k --keepParent out/Hive.app out/Hive-Mac.zip
staple_retry "out/Hive Server.app"
ditto -c -k --keepParent "out/Hive Server.app" out/hive-server-macos.zip
mkdmg() {{ for i in 1 2 3; do rm -f "$3" && hdiutil create -volname "$1" -srcfolder "$2" -format UDZO "$3" && return 0; sleep 3; done; return 1; }}
mkdir -p out/sdmg
mv "out/Hive Server.app" out/sdmg/
mkdmg "Install Hive Server" out/sdmg out/Hive-Server.dmg
mkdir -p out/dmg
mv out/Hive.app out/dmg/
mkdmg "Install Hive" out/dmg out/Hive-Mac.dmg
codesign -f -s "$id" --timestamp out/Hive-Server.dmg
codesign -f -s "$id" --timestamp out/Hive-Mac.dmg
notarize out/Hive-Server.dmg out/notary-server-dmg.log & p1=$!
notarize out/Hive-Mac.dmg out/notary-mac-dmg.log & p2=$!
wait "$p1"
wait "$p2"
staple_retry out/Hive-Server.dmg
xcrun stapler validate out/Hive-Server.dmg
staple_retry out/Hive-Mac.dmg
xcrun stapler validate out/Hive-Mac.dmg
spctl -a -vv -t open --context context:primary-signature out/Hive-Mac.dmg
spctl -a -vv -t open --context context:primary-signature out/Hive-Server.dmg
rm -rf out/app.zip out/server.zip out/notary-*.log out/s out/dmg out/sdmg
cp apps/ui/inter.woff2 harness/browser/
(cd harness/browser && zip -qr ../../out/Hive-Browser.zip . -x '.*' 'browser.test.cjs' 'chat.test.cjs' 'SPECS.md')
"#,
        td = target_dir,
        np = notary_profile
    )
}

#[cfg(test)]
mod tests {
    use super::mac_release_build_script;

    #[test]
    fn mac_release_build_script_installs_safari_pluginkit_exit_trap() {
        let script = mac_release_build_script("/tmp/target", "hive");
        for needle in [
            "trap restore_mac_safari_ext EXIT INT TERM",
            "/usr/bin/pluginkit -r \"$b/Contents/PlugIns/Safari.appex\"",
            "\"$lsreg\" -u \"$b\"",
            "\"$PWD/out/Hive.app\"",
            "\"$PWD/out/dmg/Hive.app\"",
            "\"$lsreg\" -f \"/Applications/Hive.app\"",
            "/usr/bin/pluginkit -a \"/Applications/Hive.app/Contents/PlugIns/Safari.appex\"",
            "/usr/bin/pluginkit -e use -i app.hive.mac.safari",
        ] {
            assert!(script.contains(needle), "missing {needle} in mac release build script");
        }
        let status = std::process::Command::new("bash")
            .args(["-n", "-c", &script])
            .status()
            .expect("bash -n");
        assert!(status.success(), "mac_release_build_script must pass bash -n");
    }
}
