//! Node pairing, URL opening, binary fetch cache (`p2p`), and node serving entry point.
use crate::cli::{common, local};
#[cfg(target_os = "macos")]
use crate::cli::phone_setup;
use crate::os;

pub fn save(server: &str, token: &str, id: &str) -> Result<(), String> {
    let body = serde_json::json!({ "server": server.trim_end_matches('/'), "token": token, "id": id }).to_string();
    hive_protocol::write_private_atomic(&hive_protocol::conf_path("node"), body.as_bytes()).map_err(|e| e.to_string())
}

pub fn open(url: &str) {
    let opener = if cfg!(windows) { "Start-Process" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    os::shell(&format!("{opener} '{url}'")).status().ok();
}

pub fn connect_server(target: &str, existing: Option<hive_protocol::Conf>) -> Result<hive_protocol::Conf, String> {
    let raw = target.trim();
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let (before_hash, hash) = raw.split_once('#').map_or((raw, ""), |(u, c)| (u, c));
        let (base, qs) = before_hash.split_once('?').map_or((before_hash, ""), |(u, q)| (u, q));
        let base = base.trim_end_matches('/');
        let mut code = hash.trim().strip_prefix("code=").unwrap_or(hash.trim()).to_string();
        if code.is_empty() {
            for kv in qs.split('&') {
                if let Some(c) = kv.strip_prefix("code=") { code = c.trim().to_string(); break; }
            }
        }
        if let Some(c) = existing {
            match ureq::get(&format!("{base}/api/me"))
                .timeout(std::time::Duration::from_secs(5))
                .set("authorization", &format!("Bearer {}", c.token))
                .call()
            {
                Ok(_) => return Ok(hive_protocol::Conf { server: base.into(), ..c }),
                Err(ureq::Error::Status(401 | 403, _)) => {}
                Err(_) => return Err("Can’t reach Hive Server right now (network blocked or server offline).".into()),
            }
        }
        let id = hive_protocol::stable_id(os::KIND);
        let token = local::pair_at(base, &code, os::KIND, &os::host())?;
        save(base, &token, &id)?;
        return Ok(hive_protocol::Conf { server: base.into(), token, id });
    }
    Err("Paste an https:// (or http://) pairing link from your Hive Server's Settings page.".into())
}

pub fn join() -> Result<hive_protocol::Conf, String> {
    let set_up = !local::up();
    if set_up {
        if let local::Setup::Elsewhere(ticket) = local::setup(&open)? {
            return connect_server(&ticket, None);
        }
    }
    let (id, token) = (hive_protocol::stable_id(os::KIND), local::pair_at(local::SERVER, "", os::KIND, &os::host())?);
    save(local::SERVER, &token, &id)?;
    Ok(hive_protocol::Conf { server: local::SERVER.into(), token, id })
}

pub fn serve(c: hive_protocol::Conf) {
    #[cfg(target_os = "macos")] phone_setup::start(&c);
    #[cfg(target_os = "macos")] let vitals_fn: Option<fn() -> serde_json::Value> = Some(os::collect_mac_vitals);
    #[cfg(not(target_os = "macos"))] let vitals_fn: Option<fn() -> serde_json::Value> = None;
    hive_protocol::run_with_vitals(
        c,
        hive_protocol::Node {
            kind: os::KIND, name: os::host(), package: "hive", tools: common::tools(),
            notes: format!("The owner's {}: {}_* tools. One agent drives input at a time; shell ({}) and files run alongside.", os::NAME, os::KIND, os::SHELL),
        },
        vitals_fn,
        common::run,
    )
}

pub mod p2p {
    use std::path::PathBuf;

    pub fn dir() -> PathBuf {
        hive_protocol::conf_path("node").with_file_name("")
    }

    #[cfg(not(test))]
    pub fn is_remote_server() -> bool {
        hive_protocol::load("node").is_some_and(|c| !crate::cli::local::is(&c.server))
    }

    pub fn load() -> Option<hive_protocol::Conf> {
        let c = hive_protocol::load("node")?;
        let srv = c.server.trim();
        (srv.starts_with("https://") || srv.starts_with("http://")).then_some(c)
    }

    pub fn fetch(asset: &str, name: &str) -> Result<PathBuf, String> {
        let bin = dir().join("bin");
        let exe = bin.join(if cfg!(windows) { format!("{name}.exe") } else { name.into() });
        let stamp = bin.join(format!("{name}.version"));
        if exe.exists() && std::fs::read_to_string(&stamp).unwrap_or_default() == hive_protocol::DEVICES {
            return Ok(exe);
        }
        let r = match hive_protocol::release(asset) {
            Ok(r) => r,
            Err(_) if exe.exists() => return Ok(exe),
            Err(e) => return Err(e),
        };
        std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
        let part = bin.join(format!("{name}.part"));
        std::io::copy(&mut r.into_reader(), &mut std::fs::File::create(&part).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).ok(); }
        std::fs::rename(&part, &exe).map_err(|e| e.to_string())?;
        std::fs::write(&stamp, hive_protocol::DEVICES).ok();
        Ok(exe)
    }
}
