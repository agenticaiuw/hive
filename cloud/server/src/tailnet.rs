//! How every Hive Server is reached, a laptop at home or a cloud VM alike: through its owner's own Tailscale network, built
//! into Hive (tailnet/, `hive-tailnet`), not the public internet. Only the owner's devices can reach it, end-to-end encrypted
//! by WireGuard, at http://hive.<tailnet>.ts.net. The helper's latest word is kept in `<state>/tailnet.json`.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The helper's latest word: {"login": url} until the owner signs in, {"address": url} once serving, or {"error": text}.
pub fn status(state: &Path) -> Value {
    std::fs::read(state.join("tailnet.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}))
}

pub fn address(state: &Path) -> Option<String> { status(state)["address"].as_str().map(String::from) }

pub fn why(state: &Path) -> Option<String> { status(state)["error"].as_str().map(|e| format!("Tailscale couldn't start: {e}")) }

/// Hive's build of the helper for this computer, from Hive's release, fetched once.
pub fn get(state: &Path, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
    let name = hive_protocol::tailnet_asset();
    crate::setup::fetch(&state.join("bin"), "hive-tailnet", &format!("{}/{name}", hive_protocol::RELEASES), None, progress)
}

/// Keeps the helper serving this Hive (listening on `addr` on this computer) on the tailnet, starting it again if it stops.
/// Until the owner signs in, its sign-in link is also logged, for a Hive started by its service without setup.
pub fn start(state: PathBuf, addr: String) {
    std::thread::spawn(move || loop {
        let exe = crate::setup::exe(&state.join("bin"), "hive-tailnet");
        // The helper follows Hive: a new Hive fetches the helper built with it.
        let stamp = state.join("bin").join("hive-tailnet.version");
        if std::fs::read_to_string(&stamp).unwrap_or_default() != hive_protocol::VERSION {
            std::fs::remove_file(&exe).ok();
            if get(&state, &|_, _| {}).is_ok() { std::fs::write(&stamp, hive_protocol::VERSION).ok(); }
        }
        if !exe.exists() { if let Err(e) = get(&state, &|_, _| {}) { note(&state, &json!({ "error": e })); } }
        let mut c = Command::new(&exe);
        c.args(["serve", "--name", "hive", "--to", &addr]).arg("--state").arg(state.join("tailscale"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
        match c.spawn() {
            Ok(mut child) => {
                // Its stdin stays open while Hive runs; when Hive stops, the helper does too.
                let _keep = child.stdin.take();
                for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        if let Some(u) = v["login"].as_str() { eprintln!("Sign in to Tailscale to reach this Hive Server: {u}"); }
                        note(&state, &v);
                    }
                }
                child.wait().ok();
            }
            Err(e) => note(&state, &json!({ "error": e.to_string() })),
        }
        std::thread::sleep(Duration::from_secs(5));
    });
}

fn note(state: &Path, v: &Value) { crate::private(&state.join("tailnet.json"), v.to_string()); }

fn ctl(state: &Path) -> Option<(String, String)> {
    let v = status(state);
    Some((v["ctl"].as_str()?.to_string(), v["ctl_token"].as_str()?.to_string()))
}

/// Other online Hive Servers on the same Tailscale account (excluding this server).
pub fn peers(state: &Path) -> Vec<String> {
    let Some((base, token)) = ctl(state) else { return vec![] };
    ureq::get(&format!("{base}/peers"))
        .set("authorization", &format!("Bearer {token}"))
        .timeout(Duration::from_secs(12))
        .call().ok()
        .and_then(|r| r.into_string().ok())
        .and_then(|b| serde_json::from_str::<Vec<String>>(&b).ok())
        .unwrap_or_default()
}

/// Pulls a portable backup `.tar` directly from another Hive Server on the owner's tailnet.
pub fn pull_backup(state: &Path, from: &str) -> Result<Vec<u8>, String> {
    let (base, token) = ctl(state).ok_or_else(|| "Tailscale isn't ready yet; try again in a moment.".to_string())?;
    let r = ureq::get(&format!("{base}/backup"))
        .query("from", from)
        .set("authorization", &format!("Bearer {token}"))
        .timeout(Duration::from_secs(300))
        .call()
        .map_err(|e| format!("Couldn't copy Hive from {from}: {e}"))?;
    let mut bytes = Vec::new();
    r.into_reader().read_to_end(&mut bytes).map_err(|e| format!("Backup transfer interrupted: {e}"))?;
    Ok(bytes)
}

/// Asks an older Hive Server on the same tailnet to turn itself off and point its local devices to `moved_to`.
pub fn retire_peer(state: &Path, target: &str, moved_to: Option<&str>) -> Result<(), String> {
    let (base, token) = ctl(state).ok_or_else(|| "Tailscale isn't ready yet.".to_string())?;
    let body = json!({ "moved_to": moved_to.unwrap_or("") }).to_string();
    ureq::post(&format!("{base}/retire"))
        .query("target", target)
        .set("authorization", &format!("Bearer {token}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(20))
        .send_string(&body)
        .map_err(|e| format!("Couldn't stop the old server at {target}: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_the_helpers_word() {
        let d = std::env::temp_dir().join(format!("hive-tailnet-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(address(&d).is_none());
        note(&d, &json!({ "address": "http://hive.tail1234.ts.net" }));
        assert_eq!(address(&d).as_deref(), Some("http://hive.tail1234.ts.net"));
        note(&d, &json!({ "error": "no network" }));
        assert!(why(&d).unwrap().contains("no network"));
        std::fs::remove_dir_all(&d).ok();
    }
}
