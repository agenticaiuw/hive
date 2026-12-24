//! Built-in optional Hive Server Autopilot engine: Apple MDM, Declarative Device Management (DDM),
//! North Pole Security Santa Sync (FAA + CEL + netd telemetry), and pure-Rust CRX3 hosting.
//! Runs directly inside `hive-server` when a device is not already managed by an external MDM add-on.
pub mod profiles;

use crate::args;
use crate::db::{now, Db};
use crate::hive::Hive;
use crate::http::{Req, Res};
use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use profiles::{
    build_crx_updates_xml, build_ddm_activation, build_ddm_safari_declaration,
    build_ios_applock_wake_profile, build_ios_autopilot_profile, build_macos_autopilot_profile,
    build_mdm_command_plist, build_pkg_manifest_plist, build_windows_extension_policy_ps1,
    hex_short, pack_crx3, plist_extract, AutopilotConfig, IOS_APPLOCK_ID,
};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

pub fn load_config(db: &Db) -> AutopilotConfig {
    let row = db.get("select data_json from objects where kind='autopilot_config' order by id desc limit 1", &[]);
    let Some(data) = row.and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) else {
        return AutopilotConfig::default();
    };
    let mut cfg = AutopilotConfig::default();
    if let Some(v) = data["enabled"].as_bool() { cfg.enabled = v; }
    if let Some(v) = data["server_host"].as_str() { cfg.server_host = v.trim().to_string(); }
    if let Some(v) = data["team_id"].as_str() { cfg.team_id = v.trim().to_string(); }
    if let Some(v) = data["santa_enabled"].as_bool() { cfg.santa_enabled = v; }
    if let Some(v) = data["santa_auto_allow_generated"].as_bool() { cfg.santa_auto_allow_generated = v; }
    if let Some(v) = data["ios_supervision_enabled"].as_bool() { cfg.ios_supervision_enabled = v; }
    if let Some(v) = data["browser_forcelist"].as_bool() { cfg.browser_forcelist = v; }
    if let Some(arr) = data["protected_paths"].as_array() {
        let paths: Vec<String> = arr.iter().filter_map(|x| x.as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from)).collect();
        if !paths.is_empty() { cfg.protected_paths = paths; }
    }
    cfg
}

pub fn save_config(db: &Db, patch: &Value) -> AutopilotConfig {
    let mut cfg = load_config(db);
    if let Some(v) = patch["enabled"].as_bool() { cfg.enabled = v; }
    if let Some(v) = patch["server_host"].as_str() { cfg.server_host = v.trim().to_string(); }
    if let Some(v) = patch["team_id"].as_str() { cfg.team_id = v.trim().to_string(); }
    if let Some(v) = patch["santa_enabled"].as_bool() { cfg.santa_enabled = v; }
    if let Some(v) = patch["santa_auto_allow_generated"].as_bool() { cfg.santa_auto_allow_generated = v; }
    if let Some(v) = patch["ios_supervision_enabled"].as_bool() { cfg.ios_supervision_enabled = v; }
    if let Some(v) = patch["browser_forcelist"].as_bool() { cfg.browser_forcelist = v; }
    if let Some(arr) = patch["protected_paths"].as_array() {
        let paths: Vec<String> = arr.iter().filter_map(|x| x.as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from)).collect();
        if !paths.is_empty() { cfg.protected_paths = paths; }
    }
    let data = config_json(&cfg);
    let ts = now();
    if let Some(row) = db.get("select id from objects where kind='autopilot_config' order by id desc limit 1", &[]) {
        db.run("update objects set data_json=?, updated=? where id=?", args!(data.to_string(), ts, row["id"].as_i64().unwrap_or(0)));
    } else {
        db.run(
            "insert into objects(kind, scope, status, title, data_json, created, updated) values('autopilot_config', 'owner', 'open', 'Hive Autopilot Config', ?, ?, ?)",
            args!(data.to_string(), ts, ts),
        );
    }
    cfg
}

pub fn config_json(cfg: &AutopilotConfig) -> Value {
    json!({
        "enabled": cfg.enabled,
        "server_host": cfg.server_host,
        "team_id": cfg.team_id,
        "santa_enabled": cfg.santa_enabled,
        "santa_auto_allow_generated": cfg.santa_auto_allow_generated,
        "ios_supervision_enabled": cfg.ios_supervision_enabled,
        "browser_forcelist": cfg.browser_forcelist,
        "apple_events_count": cfg.apple_events_apps.len(),
        "protected_paths": cfg.protected_paths,
    })
}

fn browser_ext_dir(hive: &Hive) -> Option<PathBuf> {
    if let Some(repo) = hive.repo.as_ref() {
        let p = repo.join("automation/browser");
        if p.join("manifest.json").exists() {
            return Some(p);
        }
    }
    let fallback = PathBuf::from("/opt/hive/automation/browser");
    if fallback.join("manifest.json").exists() {
        return Some(fallback);
    }
    let state_ext = hive.state.join("mdm/browser-ext");
    if state_ext.join("manifest.json").exists() {
        return Some(state_ext);
    }
    None
}

pub fn ensure_crx3(hive: &Hive, host_override: Option<&str>) -> Result<(Vec<u8>, String, String), String> {
    let dir = browser_ext_dir(hive).ok_or_else(|| "Browser extension source directory not found.".to_string())?;
    let key_path = hive.state.join("mdm/crx-key.pkcs8");
    let cfg = load_config(&hive.db);
    let host = host_override
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .or_else(|| (!cfg.server_host.is_empty()).then_some(cfg.server_host.as_str()));
    pack_crx3(&dir, &key_path, host)
}

pub fn enqueue_command(db: &Db, udid: &str, command_type: &str, params: &Value) -> String {
    let uuid = format!("hive-cmd-{}-{}", now(), hex_short(&format!("{udid}:{command_type}:{}", params)));
    db.run(
        "insert into mdm_commands(uuid, udid, command_type, payload_json, status, created, updated) values(?, ?, ?, ?, 'queued', ?, ?)",
        args!(uuid, udid, command_type, params.to_string(), now(), now()),
    );
    uuid
}

pub fn allow_santa_rule(
    db: &Db,
    identifier: &str,
    rule_type: &str,
    policy: &str,
    cel_expr: &str,
    custom_msg: &str,
    ttl_secs: i64,
) -> Value {
    let ts = now();
    let expires_at = if ttl_secs > 0 { ts + ttl_secs * 1000 } else { 0 };
    db.run(
        "insert into santa_rules(identifier, rule_type, policy, cel_expr, custom_msg, expires_at, created) values(?, ?, ?, ?, ?, ?, ?) \
         on conflict(identifier, rule_type) do update set policy=excluded.policy, cel_expr=excluded.cel_expr, custom_msg=excluded.custom_msg, expires_at=excluded.expires_at",
        args!(identifier, rule_type, policy, cel_expr, custom_msg, expires_at, ts),
    );
    json!({
        "ok": true,
        "identifier": identifier,
        "rule_type": rule_type,
        "policy": policy,
        "cel_expr": cel_expr,
        "expires_at": expires_at
    })
}

fn decode_maybe_compressed(headers: &std::collections::HashMap<String, String>, body: &[u8]) -> Vec<u8> {
    if body.is_empty() {
        return Vec::new();
    }
    let enc = headers.get("content-encoding").map(|v| v.to_ascii_lowercase()).unwrap_or_default();
    let mut out = Vec::new();
    if enc.contains("gzip") && GzDecoder::new(body).read_to_end(&mut out).is_ok() {
        return out;
    }
    if enc.contains("deflate") {
        if ZlibDecoder::new(body).read_to_end(&mut out).is_ok() {
            return out;
        }
        out.clear();
        if DeflateDecoder::new(body).read_to_end(&mut out).is_ok() {
            return out;
        }
    }
    body.to_vec()
}

pub fn handle_public(hive: &Hive, req: &Req, parts: &[&str]) -> Option<Res> {
    let m = req.method.as_str();
    match (m, parts) {
        // --- Apple MDM Check-in & Connect ---
        ("PUT" | "POST", ["mdm", "checkin"]) => {
            let xml = String::from_utf8_lossy(&req.body);
            let msg_type = plist_extract(&xml, "MessageType", "string").unwrap_or_default();
            let udid = plist_extract(&xml, "UDID", "string").unwrap_or_default();
            if udid.is_empty() {
                return Some(Res::err(400, "Missing UDID in MDM check-in."));
            }
            let ts = now();
            match msg_type.as_str() {
                "Authenticate" => {
                    let name = plist_extract(&xml, "DeviceName", "string").unwrap_or_else(|| "Apple Device".into());
                    let os = plist_extract(&xml, "OSVersion", "string").unwrap_or_default();
                    let platform = if xml.contains("Mac") || xml.contains("macOS") { "macOS" } else { "iOS" };
                    db_upsert_device(&hive.db, &udid, &name, platform, &os, ts);
                }
                "TokenUpdate" => {
                    let push_magic = plist_extract(&xml, "PushMagic", "string").unwrap_or_default();
                    let topic = plist_extract(&xml, "Topic", "string").unwrap_or_default();
                    let token = plist_extract(&xml, "Token", "data").unwrap_or_default();
                    hive.db.run(
                        "update mdm_devices set push_magic=?, topic=?, token_b64=?, last_seen=? where udid=?",
                        args!(push_magic, topic, token, ts, udid),
                    );
                }
                "CheckOut" => {
                    hive.db.run("update mdm_devices set enrolled=0, last_seen=? where udid=?", args!(ts, udid));
                }
                _ => {}
            }
            Some(Res::new(200, "application/xml; charset=utf-8", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict/></plist>"))
        }
        ("PUT" | "POST", ["mdm", "connect"]) => {
            let xml = String::from_utf8_lossy(&req.body);
            let udid = plist_extract(&xml, "UDID", "string").unwrap_or_default();
            let status = plist_extract(&xml, "Status", "string").unwrap_or_default();
            let cmd_uuid = plist_extract(&xml, "CommandUUID", "string").unwrap_or_default();
            if !udid.is_empty() {
                hive.db.run("update mdm_devices set last_seen=? where udid=?", args!(now(), udid));
            }
            if !cmd_uuid.is_empty() && !status.is_empty() {
                let st = match status.as_str() {
                    "Acknowledged" => "acked",
                    "Error" | "CommandFormatError" => "error",
                    _ => "sent",
                };
                hive.db.run(
                    "update mdm_commands set status=?, result=?, updated=? where uuid=?",
                    args!(st, xml.chars().take(4000).collect::<String>(), now(), cmd_uuid),
                );
            }
            if let Some(next) = hive.db.get(
                "select uuid, command_type, payload_json from mdm_commands where udid=? and status='queued' order by id asc limit 1",
                args!(udid),
            ) {
                let uuid = s(&next["uuid"]);
                let ctype = s(&next["command_type"]);
                let params: Value = serde_json::from_str(&s(&next["payload_json"])).unwrap_or(json!({}));
                hive.db.run("update mdm_commands set status='sent', updated=? where uuid=?", args!(now(), uuid));
                let plist = build_mdm_command_plist(&uuid, &ctype, &params);
                return Some(Res::new(200, "application/xml; charset=utf-8", plist));
            }
            Some(Res::new(200, "application/xml; charset=utf-8", ""))
        }

        // --- Apple Declarative Device Management (DDM) JSON Endpoints ---
        ("GET", ["mdm", "ddm", "tokens"]) => {
            let cfg = load_config(&hive.db);
            let safari = build_ddm_safari_declaration(&cfg.team_id);
            let act = build_ddm_activation(&cfg.team_id);
            let tok = hex_short(&format!("{}:{}", safari["ServerToken"], act["ServerToken"]));
            Some(Res::json(&json!({
                "SyncTokens": {
                    "Timestamp": format!("{}", now() / 1000),
                    "DeclarationsToken": tok
                }
            })))
        }
        ("GET", ["mdm", "ddm", "declaration-items"]) => {
            let cfg = load_config(&hive.db);
            let safari = build_ddm_safari_declaration(&cfg.team_id);
            let act = build_ddm_activation(&cfg.team_id);
            let tok = hex_short(&format!("{}:{}", safari["ServerToken"], act["ServerToken"]));
            Some(Res::json(&json!({
                "Declarations": {
                    "Activations": [{ "Identifier": act["Identifier"], "ServerToken": act["ServerToken"] }],
                    "Configurations": [{ "Identifier": safari["Identifier"], "ServerToken": safari["ServerToken"] }],
                    "Assets": [],
                    "Management": []
                },
                "DeclarationsToken": tok
            })))
        }
        ("GET", ["mdm", "ddm", "declaration", "activation", _]) => {
            let cfg = load_config(&hive.db);
            Some(Res::json(&build_ddm_activation(&cfg.team_id)))
        }
        ("GET", ["mdm", "ddm", "declaration", "configuration", _]) => {
            let cfg = load_config(&hive.db);
            Some(Res::json(&build_ddm_safari_declaration(&cfg.team_id)))
        }
        ("PUT" | "POST", ["mdm", "ddm", "status"]) => {
            let b = req.json();
            hive.db.run(
                "insert into santa_events(machine_id, kind, detail, at) values('ddm', 'ddm_status', ?, ?)",
                args!(b.to_string().chars().take(2000).collect::<String>(), now()),
            );
            Some(Res::new(204, "application/json", ""))
        }

        // --- North Pole Security Santa Sync (FAA + CEL + Telemetry) ---
        ("POST", ["santa", "preflight", machine_id]) => {
            let raw = decode_maybe_compressed(&req.headers, &req.body);
            let b: Value = serde_json::from_slice(&raw).unwrap_or(json!({}));
            hive.db.run(
                "insert into santa_events(machine_id, kind, detail, at) values(?, 'preflight', ?, ?)",
                args!(*machine_id, format!("{} {}", s(&b["hostname"]), s(&b["santa_version"])).trim().to_string(), now()),
            );
            Some(Res::json(&json!({
                "client_mode": "MONITOR",
                "batch_size": 100,
                "full_sync_interval": 60,
                "clean_sync": true,
                "enable_bundles": true,
                "enable_transitive_rules": true,
                "sync_type": "CLEAN"
            })))
        }
        ("POST", ["santa", "ruledownload", _machine_id]) => {
            let cfg = load_config(&hive.db);
            let ts = now();
            hive.db.run("delete from santa_rules where expires_at > 0 and expires_at < ?", args!(ts));
            let mut rules: Vec<Value> = Vec::new();
            if !cfg.team_id.is_empty() {
                rules.push(json!({
                    "identifier": cfg.team_id,
                    "policy": "ALLOWLIST",
                    "rule_type": "TEAMID",
                    "custom_msg": "Hive signed binary"
                }));
            }
            for r in hive.db.all("select identifier, rule_type, policy, cel_expr, custom_msg from santa_rules order by id asc", &[]) {
                let mut item = json!({
                    "identifier": s(&r["identifier"]),
                    "rule_type": s(&r["rule_type"]),
                    "policy": s(&r["policy"]),
                });
                let cel = s(&r["cel_expr"]);
                if !cel.is_empty() { item["cel_expr"] = json!(cel); }
                let msg = s(&r["custom_msg"]);
                if !msg.is_empty() { item["custom_msg"] = json!(msg); }
                rules.push(item);
            }
            let watch_items: Vec<Value> = cfg.protected_paths.iter().enumerate().map(|(i, p)| {
                json!({
                    "name": format!("hive_guard_{i}"),
                    "path": p,
                    "rule_type": "PathsWithAllowedProcesses",
                    "allow_read_access": false,
                    "audit_only": false,
                    "allowed_signing_ids": if cfg.team_id.is_empty() { vec!["app.hive.mac".to_string()] } else { vec![format!("{}:app.hive.mac", cfg.team_id), format!("{}:app.hive.rootd", cfg.team_id)] }
                })
            }).collect();
            Some(Res::json(&json!({
                "rules": rules,
                "file_access_watch_items": watch_items
            })))
        }
        ("POST", ["santa", "eventupload", machine_id]) => {
            let raw = decode_maybe_compressed(&req.headers, &req.body);
            let b: Value = serde_json::from_slice(&raw).unwrap_or(json!({}));
            let events = b["events"].as_array().cloned().unwrap_or_default();
            for ev in events.iter().take(50) {
                let detail = format!("{} ({})", s(&ev["file_path"]), s(&ev["decision"]));
                hive.db.run(
                    "insert into santa_events(machine_id, kind, detail, at) values(?, 'exec', ?, ?)",
                    args!(*machine_id, detail, now()),
                );
            }
            Some(Res::json(&json!({"ok": true, "recorded": events.len()})))
        }
        ("POST", ["santa", "postflight", _machine_id]) => Some(Res::json(&json!({"ok": true}))),

        // --- Self-Hosted CRX3 Extension Distribution ---
        ("GET", ["ext", "updates.xml"]) => {
            let cfg = load_config(&hive.db);
            let host = if cfg.server_host.is_empty() { "127.0.0.1:8790" } else { &cfg.server_host };
            match ensure_crx3(hive, Some(host)) {
                Ok((_, ext_id, ver)) => Some(Res::new(200, "application/xml; charset=utf-8", build_crx_updates_xml(host, &ext_id, &ver))),
                Err(e) => Some(Res::err(503, &e)),
            }
        }
        ("GET", ["ext", "hive.crx"]) => match ensure_crx3(hive, None) {
            Ok((bytes, _, _)) => Some(Res::new(200, "application/x-chrome-extension", bytes)),
            Err(e) => Some(Res::err(503, &e)),
        },
        _ => None,
    }
}

pub fn handle_admin(hive: &Hive, req: &Req, parts: &[&str], b: &Value) -> Option<Res> {
    let m = req.method.as_str();
    match (m, parts) {
        ("GET", ["api", "lan", "status"]) => {
            let ips: Vec<std::net::IpAddr> = [("0.0.0.0:0", "192.0.2.1:80"), ("0.0.0.0:0", "192.168.0.1:80"), ("[::]:0", "[2001:db8::1]:80")].into_iter().filter_map(|(b, t)| { let s = std::net::UdpSocket::bind(b).ok()?; s.connect(t).ok()?; let ip = s.local_addr().ok()?.ip(); (!ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast()).then_some(ip) }).fold(Vec::new(), |mut a, ip| { if !a.contains(&ip) { a.push(ip); } a });
            let port = hive.local.rsplit(':').next().and_then(|p| p.trim_end_matches('/').parse::<u16>().ok()).unwrap_or(8790);
            let direct_urls: Vec<String> = ips.iter().map(|ip| match ip { std::net::IpAddr::V4(v) => format!("http://{v}:{port}"), std::net::IpAddr::V6(v) => format!("http://[{v}]:{port}") }).collect();
            Some(Res::json(&json!({"ok": true, "lan_ips": ips.iter().map(ToString::to_string).collect::<Vec<_>>(), "direct_urls": direct_urls, "edge_url": crate::edge::load_config(&hive.db).worker_url, "classroom_direct_ready": !direct_urls.is_empty()})))
        }
        ("GET", ["api", "apps", "generated-mac"]) => {
            let rows = hive.db.all("select id, title, data_json, updated from objects where kind='generated_mac_app' and status!='archived' order by updated desc limit 50", &[]);
            let items: Vec<Value> = rows.into_iter().map(|r| {
                let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(json!({}));
                d["id"] = r["id"].clone(); d["title"] = r["title"].clone(); d["updated"] = r["updated"].clone();
                d
            }).collect();
            Some(Res::json(&json!({"ok": true, "apps": items})))
        }
        ("POST", ["api", "apps", "generate-mac"]) => {
            let name = s(&b["name"]).trim().to_string();
            if name.is_empty() { return Some(Res::err(400, "Give an app `name`.")); }
            let Some(mac) = hive.db.get("select * from nodes where kind='mac' and seen > ? order by seen desc limit 1", args!(now() - 90_000)) else {
                return Some(Res::err(503, "No Mac is connected right now. Open Hive on your Mac or run `hive generate-app --name \"...\"` locally."));
            };
            match hive.call_node(&mac, "mac_generate_app", b, 0, 90) {
                Ok(res) => {
                    let parsed: Value = serde_json::from_str(&s(&res["text"])).unwrap_or(res);
                    let cdhash = s(&parsed["cdhash"]);
                    let cfg = load_config(&hive.db);
                    if cfg.santa_auto_allow_generated && !cdhash.is_empty() {
                        let _ = allow_santa_rule(&hive.db, &cdhash, "CDHASH", "ALLOWLIST", "", &format!("Hive generated Mac app: {name}"), 0);
                    }
                    let ts = now();
                    hive.db.run(
                        "insert into objects(kind, scope, status, title, data_json, created, updated) values('generated_mac_app', 'owner', 'open', ?, ?, ?, ?)",
                        args!(name, parsed.to_string(), ts, ts),
                    );
                    Some(Res::json(&json!({"ok": true, "app": parsed, "santa_allowlisted": cfg.santa_auto_allow_generated && !cdhash.is_empty()})))
                }
                Err(e) => Some(Res::err(400, &e)),
            }
        }
        ("GET", ["api", "autopilot", "status"]) => {
            let cfg = load_config(&hive.db);
            let crx = ensure_crx3(hive, None).ok().map(|(bytes, id, ver)| json!({"ext_id": id, "version": ver, "size": bytes.len()}));
            let devices = hive.db.all("select udid, name, platform, os_version, enrolled, last_seen from mdm_devices order by last_seen desc", &[]);
            let commands = hive.db.all("select id, uuid, udid, command_type, status, updated from mdm_commands order by id desc limit 20", &[]);
            let santa_rules = hive.db.all("select identifier, rule_type, policy, cel_expr, custom_msg, expires_at from santa_rules order by id desc limit 30", &[]);
            let santa_events = hive.db.all("select machine_id, kind, detail, at from santa_events order by id desc limit 20", &[]);
            let rootd_socket = Path::new("/var/run/hive-rootd.sock").exists();
            Some(Res::json(&json!({
                "config": config_json(&cfg),
                "crx": crx,
                "rootd_installed": rootd_socket,
                "devices": devices,
                "commands": commands,
                "santa_rules": santa_rules,
                "santa_events": santa_events,
                "supervision_guide": supervision_benefits_summary()
            })))
        }
        ("POST", ["api", "autopilot", "config"]) => {
            let cfg = save_config(&hive.db, b);
            Some(Res::json(&json!({"ok": true, "config": config_json(&cfg)})))
        }
        ("GET", ["api", "autopilot", "profile", "macos.mobileconfig"]) => {
            let cfg = load_config(&hive.db);
            let ext_id = ensure_crx3(hive, None).ok().map(|(_, id, _)| id);
            let xml = build_macos_autopilot_profile(&cfg, ext_id.as_deref());
            Some(
                Res::new(200, "application/x-apple-aspen-config", xml)
                    .header("Content-Disposition", "attachment; filename=\"Hive-Autopilot-macOS.mobileconfig\""),
            )
        }
        ("GET", ["api", "autopilot", "profile", "ios.mobileconfig"]) => {
            let xml = build_ios_autopilot_profile();
            Some(
                Res::new(200, "application/x-apple-aspen-config", xml)
                    .header("Content-Disposition", "attachment; filename=\"Hive-Autopilot-iOS.mobileconfig\""),
            )
        }
        ("GET", ["api", "autopilot", "profile", "windows.ps1"]) => {
            let cfg = load_config(&hive.db);
            let host = if cfg.server_host.is_empty() { "127.0.0.1:8790" } else { &cfg.server_host };
            let ext_id = ensure_crx3(hive, Some(host)).map(|(_, id, _)| id).unwrap_or_else(|_| "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
            let ps1 = build_windows_extension_policy_ps1(host, &ext_id);
            Some(
                Res::new(200, "text/plain; charset=utf-8", ps1)
                    .header("Content-Disposition", "attachment; filename=\"Hive-Browser-Extension-Policy.ps1\""),
            )
        }
        ("GET", ["api", "autopilot", "pkg-manifest.plist"]) => {
            let cfg = load_config(&hive.db);
            let host = if cfg.server_host.is_empty() { "127.0.0.1:8790" } else { &cfg.server_host };
            let url = format!("https://{host}/api/autopilot/Hive.pkg");
            Some(Res::new(200, "application/xml; charset=utf-8", build_pkg_manifest_plist(&url, &hive.version, "", 0)))
        }
        ("POST", ["api", "autopilot", "devices", udid, "command"]) => {
            let ctype = s(&b["command_type"]);
            if ctype.is_empty() {
                return Some(Res::err(400, "Give `command_type`."));
            }
            let mut uuids = Vec::new();
            if ctype == "RemoteWake" {
                let wake_xml = build_ios_applock_wake_profile();
                uuids.push(enqueue_command(&hive.db, udid, "InstallProfile", &json!({"payload_xml": wake_xml})));
                uuids.push(enqueue_command(&hive.db, udid, "RemoveProfile", &json!({"identifier": IOS_APPLOCK_ID})));
            } else if ctype == "AutoPairIOS" {
                let cfg = crate::edge::load_config(&hive.db);
                let url = if cfg.enabled && !cfg.worker_url.is_empty() { cfg.worker_url } else { hive.local.clone() };
                let tok = std::fs::read_to_string(hive.state.join("phone-token")).unwrap_or_default().trim().to_string();
                uuids.push(enqueue_command(&hive.db, udid, "ManagedAppConfig", &json!({"bundle_id": "app.hive.xctrunner", "url": url, "token": tok})));
            } else {
                uuids.push(enqueue_command(&hive.db, udid, &ctype, &b["params"]));
            }
            Some(Res::json(&json!({"ok": true, "command_uuids": uuids})))
        }
        ("POST", ["api", "autopilot", "santa", "allow-temp"]) => {
            let ident = s(&b["identifier"]);
            if ident.is_empty() {
                return Some(Res::err(400, "Give `identifier` (CDHash, SHA-256, SigningID, or TeamID)."));
            }
            let rtype = b["rule_type"].as_str().unwrap_or("CDHASH");
            let ttl = b["ttl_secs"].as_i64().unwrap_or(300).clamp(0, 86_400);
            let msg = b["custom_msg"].as_str().unwrap_or("Approved via Hive");
            let cel = if ttl > 0 {
                let start = now() / 1000;
                format!("policy_for_range({start}, {}, 'ALLOWLIST')", start + ttl)
            } else {
                String::new()
            };
            let policy = if cel.is_empty() { "ALLOWLIST" } else { "CEL" };
            Some(Res::json(&allow_santa_rule(&hive.db, &ident, rtype, policy, &cel, msg, ttl)))
        }
        _ => None,
    }
}

fn db_upsert_device(db: &Db, udid: &str, name: &str, platform: &str, os_ver: &str, ts: i64) {
    db.run(
        "insert into mdm_devices(udid, name, platform, os_version, push_magic, topic, token_b64, enrolled, last_seen) values(?, ?, ?, ?, '', '', '', 1, ?) \
         on conflict(udid) do update set name=excluded.name, platform=excluded.platform, os_version=excluded.os_version, enrolled=1, last_seen=excluded.last_seen",
        args!(udid, name, platform, os_ver, ts),
    );
}

pub fn supervision_benefits_summary() -> Value {
    json!({
        "tier1_default": {
            "title": "Standard Hive (Zero Setup)",
            "wipe_required": false,
            "summary": "Drag Hive.app to Applications and open. Zero MDM profiles, zero device wipe, works out of the box."
        },
        "mac_autopilot": {
            "title": "Mac Autopilot (1 Double-Click)",
            "wipe_required": false,
            "benefits": [
                "Permanent Full Disk Access, Accessibility, Calendar, Reminders & curated AppleEvents that survive every app update",
                "Eliminates macOS 15+ monthly Screen Recording re-authorization popups forever",
                "Auto-installs Hive's browser extension in Chrome, Brave, Edge & Safari (DDM AlwaysOn) with zero unzipping",
                "Optional root helper (app.hive.rootd) & North Pole Santa kernel file/execution guardrails"
            ],
            "limits": [
                "One-time Screen Recording & Mic consent still required by Apple; SecurityAgent dialogs keep kernel Secure Event Input.",
                "Apple allows one MDM server per device. If your iPhone/Mac is already managed by an external MDM add-on, manage it there instead of enrolling here."
            ]
        },
        "ios_supervised": {
            "title": "Supervised iPhone / iPad (Optional Power Tier)",
            "wipe_required": true,
            "wipe_note": "Apple requires a one-time Apple Configurator backup → erase → restore on personal phones. Completely optional.",
            "benefits": [
                "Zero-paste HTTPS auto-pairing (via Managed App Config) on launch #1",
                "Pre-authorized loopback VPN tunnel with zero Face ID / Passcode VPN prompt",
                "Safari Web Extension auto-enabled (AlwaysOn, all sites) via Apple DDM",
                "Live app discovery & remote wake when evicted; silent MDM app updates require Ad Hoc/Enterprise or App Store/TestFlight signing; Apple Development builds update via in-app 1-tap OTA."
            ],
            "limits": [
                "Apple allows one MDM server per device. If your iPhone/Mac is already managed by an external MDM add-on, manage it there instead of enrolling here.",
                "Free Apple IDs still require SideStore (Apple validates code signing even under MDM). Closed-app wake word uses iOS Vocal Shortcuts."
            ]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn macos_autopilot_profile_covers_pppc_screen_nag_browsers_and_santa() {
        let cfg = AutopilotConfig {
            server_host: "hive.example.internal".into(),
            team_id: "TEAM123456".into(),
            santa_enabled: true,
            ..Default::default()
        };
        let ext_id = "abcdefghijklmnopabcdefghijklmnop";
        let xml = build_macos_autopilot_profile(&cfg, Some(ext_id));
        for must in [
            "com.apple.TCC.configuration-profile-policy",
            "SystemPolicyAllFiles",
            "SystemPolicySysAdminFiles",
            "Accessibility",
            "PostEvent",
            "AppleEvents",
            "AEReceiverIdentifier",
            "AllowStandardUserToSetSystemService",
            "forceBypassScreenCaptureAlert",
            "com.apple.servicemanagement",
            "com.apple.BTMNotificationAgent",
            "com.google.Chrome",
            "com.brave.Browser",
            "com.microsoft.edgemac",
            "ExtensionInstallForcelist",
            "com.northpolesec.santa.netd",
            "TEAM123456",
            "https://hive.example.internal/ext/updates.xml",
            "https://hive.example.internal/santa/",
        ] {
            assert!(xml.contains(must), "missing {must} in macOS Autopilot profile");
        }
    }

    #[test]
    fn ddm_safari_declaration_enables_mac_and_ios_extensions_always_on() {
        let decl = build_ddm_safari_declaration("TEAM123456");
        assert_eq!(decl["Type"], "com.apple.configuration.safari.extensions.settings");
        let managed = &decl["Payload"]["ManagedExtensions"];
        assert_eq!(managed["app.hive.mac.safari (TEAM123456)"]["State"], "AlwaysOn");
        assert_eq!(managed["app.hive.xctrunner.safari (TEAM123456)"]["State"], "AlwaysOn");
        assert_eq!(managed["app.hive.xctrunner.safari (TEAM123456)"]["AllowedDomains"][0], "*");
    }

    #[test]
    fn pure_rust_crx3_packer_matches_openssl_spki_and_produces_valid_crx3() {
        let tmp = std::env::temp_dir().join(format!("hive-crx3-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ext_dir = tmp.join("ext");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(ext_dir.join("manifest.json"), r#"{"manifest_version":3,"name":"Hive Test","version":"1.2.3"}"#).unwrap();
        std::fs::write(ext_dir.join("worker.js"), "console.log('hive');").unwrap();
        let key_path = tmp.join("crx.pkcs8");
        let (crx, ext_id, version) = pack_crx3(&ext_dir, &key_path, Some("hive.local")).expect("pack_crx3");
        assert_eq!(&crx[..4], b"Cr24");
        assert_eq!(u32::from_le_bytes(crx[4..8].try_into().unwrap()), 3);
        assert_eq!(ext_id.len(), 32);
        assert!(ext_id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
        assert_eq!(version, "1.2.3");

        // Verify our Rust SPKI matches OpenSSL byte-for-byte!
        let pkcs8 = std::fs::read(&key_path).unwrap();
        let key = ring::signature::RsaKeyPair::from_pkcs8(&pkcs8)
            .or_else(|_| ring::signature::RsaKeyPair::from_der(&pkcs8))
            .unwrap();
        let rust_spki = profiles::rsa_pkcs1_to_spki_der(key.public().as_ref());
        let ossl_spki = Command::new("openssl")
            .args(["pkey", "-inform", "DER", "-in"])
            .arg(&key_path)
            .args(["-pubout", "-outform", "DER"])
            .output()
            .expect("openssl pkey")
            .stdout;
        assert_eq!(rust_spki, ossl_spki, "Rust SPKI DER must match OpenSSL SPKI DER byte-for-byte");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mdm_checkin_command_queue_and_santa_sync_round_trip() {
        let db = Db::open(":memory:");
        let ts = now();
        db_upsert_device(&db, "UDID-1", "Test iPhone", "iOS", "18.2", ts);
        let cmd1 = enqueue_command(&db, "UDID-1", "ManagedAppConfig", &json!({"url": "https://hive-edge.example.workers.dev", "token": "tok"}));
        let plist = build_mdm_command_plist(&cmd1, "ManagedAppConfig", &json!({"url": "https://hive-edge.example.workers.dev", "token": "tok"}));
        assert!(plist.contains("ApplicationConfiguration") && plist.contains("app.hive.xctrunner"));
        let res = allow_santa_rule(&db, "deadbeef", "CDHASH", "CEL", "policy_for_range(1, 2, 'ALLOWLIST')", "temp ok", 300);
        assert_eq!(res["ok"], true);
        let count: i64 = db.get("select count(*) as c from santa_rules", &[]).unwrap()["c"].as_i64().unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn supervision_guide_states_https_pairing_single_mdm_and_ios_signing_rules() {
        let guide = supervision_benefits_summary().to_string();
        assert!(guide.contains("Zero-paste HTTPS auto-pairing (via Managed App Config)"));
        assert!(guide.contains("Apple allows one MDM server per device."));
        assert!(guide.contains("Ad Hoc/Enterprise or App Store/TestFlight signing"));
        assert!(guide.contains("in-app 1-tap OTA"));
        assert!(!guide.contains("Zero-paste P2P"));
        assert!(!guide.contains("Zero Cloudflare"));
    }
}
