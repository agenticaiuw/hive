//! Authenticated Autopilot, LAN status, generated Mac apps, profile download, and Santa admin routes.

use super::apns::{wake_device, CurlHttp2Transport};
use super::enrollment::{build_enrollment_profile, pkg_metadata, serve_hive_pkg_req, PUBLIC_HIVE_PKG_PATH};
use super::profiles::{build_ios_applock_wake_profile, build_ios_autopilot_profile, build_macos_autopilot_profile_with_mode, build_pkg_manifest_plist, build_windows_extension_policy_ps1, IOS_APPLOCK_ID};
use super::santa_policy::{load_policy, policy_santa_mode, public_policy_json, save_policy};
use super::{
    allow_santa_rule, config_json, enqueue_command, ensure_crx3, load_config, s, save_config,
    supervision_benefits_summary, MdmCtx,
};
use crate::args;
use crate::db::now;
use crate::http::{Req, Res};
use serde_json::{json, Value};
use std::path::Path;

pub fn handle_admin(ctx: &MdmCtx<'_>, req: &Req, parts: &[&str], b: &Value) -> Option<Res> {
    let m = req.method.as_str();
    match (m, parts) {
        ("GET", ["api", "lan", "status"]) => {
            let ips: Vec<std::net::IpAddr> = [("0.0.0.0:0", "192.0.2.1:80"), ("0.0.0.0:0", "192.168.0.1:80"), ("[::]:0", "[2001:db8::1]:80")].into_iter().filter_map(|(b, t)| { let s = std::net::UdpSocket::bind(b).ok()?; s.connect(t).ok()?; let ip = s.local_addr().ok()?.ip(); (!ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast()).then_some(ip) }).fold(Vec::new(), |mut a, ip| { if !a.contains(&ip) { a.push(ip); } a });
            let port = ctx.local.rsplit(':').next().and_then(|p| p.trim_end_matches('/').parse::<u16>().ok()).unwrap_or(8790);
            let direct_urls: Vec<String> = ips.iter().map(|ip| match ip { std::net::IpAddr::V4(v) => format!("http://{v}:{port}"), std::net::IpAddr::V6(v) => format!("http://[{v}]:{port}") }).collect();
            Some(Res::json(&json!({"ok": true, "lan_ips": ips.iter().map(ToString::to_string).collect::<Vec<_>>(), "direct_urls": direct_urls, "edge_url": crate::db::config::load_edge_config(ctx.db).worker_url, "classroom_direct_ready": !direct_urls.is_empty()})))
        }
        ("GET", ["api", "apps", "generated-mac"]) => {
            let rows = ctx.db.all("select id, title, data_json, updated from objects where kind='generated_mac_app' and status!='archived' order by updated desc limit 50", &[]);
            let items: Vec<Value> = rows.into_iter().map(|r| {
                let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(json!({}));
                d["id"] = r["id"].clone();
                d["title"] = r["title"].clone();
                d["updated"] = r["updated"].clone();
                d
            }).collect();
            Some(Res::json(&json!({"ok": true, "apps": items})))
        }
        ("POST", ["api", "apps", "generate-mac"]) => {
            let name = s(&b["name"]).trim().to_string();
            if name.is_empty() { return Some(Res::err(400, "Give an app `name`.")); }
            let Some(mac) = ctx.db.get("select * from nodes where kind='mac' and seen > ? order by seen desc limit 1", args!(now() - 90_000)) else {
                return Some(Res::err(503, "No Mac is connected right now. Open Hive on your Mac or run `hive generate-app --name \"...\"` locally."));
            };
            match (ctx.call_node)(&mac, "mac_generate_app", b, 0, 90) {
                Ok(res) => {
                    let parsed: Value = serde_json::from_str(&s(&res["text"])).unwrap_or(res);
                    let cdhash = s(&parsed["cdhash"]);
                    let cfg = load_config(ctx.db);
                    if cfg.santa_auto_allow_generated && !cdhash.is_empty() {
                        let _ = allow_santa_rule(ctx.db, &cdhash, "CDHASH", "ALLOWLIST", "", &format!("Hive generated Mac app: {name}"), 0);
                    }
                    let ts = now();
                    ctx.db.run(
                        "insert into objects(kind, scope, status, title, data_json, created, updated) values('generated_mac_app', 'owner', 'open', ?, ?, ?, ?)",
                        args!(name, parsed.to_string(), ts, ts),
                    );
                    Some(Res::json(&json!({"ok": true, "app": parsed, "santa_allowlisted": cfg.santa_auto_allow_generated && !cdhash.is_empty()})))
                }
                Err(e) => Some(Res::err(400, &e)),
            }
        }
        ("GET", ["api", "autopilot", "status"]) => {
            let cfg = load_config(ctx.db);
            let crx = ensure_crx3(ctx.db, ctx.state, ctx.repo, None).ok().map(|(bytes, id, ver)| json!({"ext_id": id, "version": ver, "size": bytes.len()}));
            let devices = ctx.db.all("select udid, name, platform, os_version, enrolled, last_seen from mdm_devices order by last_seen desc", &[]);
            let commands = ctx.db.all("select id, uuid, udid, command_type, status, updated from mdm_commands order by id desc limit 20", &[]);
            let santa_rules = ctx.db.all("select identifier, rule_type, policy, cel_expr, custom_msg, expires_at from santa_rules order by id desc limit 30", &[]);
            let santa_events = ctx.db.all("select machine_id, kind, detail, at from santa_events order by id desc limit 20", &[]);
            let rootd_socket = Path::new("/var/run/hive-rootd.sock").exists();
            Some(Res::json(&json!({
                "config": config_json(&cfg), "policy": public_policy_json(&load_policy(ctx.db)), "crx": crx,
                "rootd_installed": rootd_socket, "devices": devices, "commands": commands,
                "santa_rules": santa_rules, "santa_events": santa_events, "supervision_guide": supervision_benefits_summary()
            })))
        }
        ("GET", ["api", "autopilot", "policy"]) => Some(Res::json(&json!({"ok": true, "policy": public_policy_json(&load_policy(ctx.db))}))),
        ("POST", ["api", "autopilot", "policy"]) => Some(save_policy(ctx.db, b).map(|p| Res::json(&json!({"ok": true, "policy": public_policy_json(&p)}))).unwrap_or_else(|e| Res::err(400, &e))),
        ("POST", ["api", "autopilot", "config"]) => {
            let cfg = save_config(ctx.db, b);
            Some(Res::json(&json!({"ok": true, "config": config_json(&cfg)})))
        }
        ("GET", ["api", "autopilot", "profile", "macos.mobileconfig"]) => {
            let (cfg, policy) = (load_config(ctx.db), load_policy(ctx.db));
            let ext_id = ensure_crx3(ctx.db, ctx.state, ctx.repo, None).ok().map(|(_, id, _)| id);
            Some(Res::new(200, "application/x-apple-aspen-config", build_macos_autopilot_profile_with_mode(&cfg, ext_id.as_deref(), policy_santa_mode(&policy))).header("Content-Disposition", "attachment; filename=\"Hive-Autopilot-macOS.mobileconfig\""))
        }
        ("GET", ["api", "autopilot", "profile", "enrollment.mobileconfig"]) => {
            let (cfg, policy, edge) = (load_config(ctx.db), load_policy(ctx.db), crate::db::config::load_edge_config(ctx.db).worker_url);
            Some(match build_enrollment_profile(&cfg, &policy, (!edge.is_empty()).then_some(edge.as_str())) {
                Ok(xml) => Res::new(200, "application/x-apple-aspen-config", xml).header("Content-Disposition", "attachment; filename=\"Hive-MDM-Enrollment.mobileconfig\""),
                Err(e) => Res::err(400, &e),
            })
        }
        ("GET" | "HEAD", ["api", "autopilot", "Hive.pkg"]) => Some(serve_hive_pkg_req(&load_policy(ctx.db), m == "HEAD")),
        ("GET", ["api", "autopilot", "profile", "ios.mobileconfig"]) => {
            Some(Res::new(200, "application/x-apple-aspen-config", build_ios_autopilot_profile()).header("Content-Disposition", "attachment; filename=\"Hive-Autopilot-iOS.mobileconfig\""))
        }
        ("GET", ["api", "autopilot", "profile", "windows.ps1"]) => {
            let cfg = load_config(ctx.db);
            let host = if cfg.server_host.is_empty() { "127.0.0.1:8790" } else { &cfg.server_host };
            let ext_id = ensure_crx3(ctx.db, ctx.state, ctx.repo, Some(host)).map(|(_, id, _)| id).unwrap_or_else(|_| "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
            Some(Res::new(200, "text/plain; charset=utf-8", build_windows_extension_policy_ps1(host, &ext_id)).header("Content-Disposition", "attachment; filename=\"Hive-Browser-Extension-Policy.ps1\""))
        }
        ("GET", ["api", "autopilot", "pkg-manifest.plist"]) => {
            let (cfg, policy) = (load_config(ctx.db), load_policy(ctx.db));
            let host = if cfg.server_host.is_empty() { "127.0.0.1:8790" } else { &cfg.server_host };
            let (sha256, size) = pkg_metadata(&policy);
            Some(Res::new(200, "application/xml; charset=utf-8", build_pkg_manifest_plist(&format!("https://{host}{PUBLIC_HIVE_PKG_PATH}"), ctx.version, &sha256, size)))
        }
        ("POST", ["api", "autopilot", "devices", udid, "wake"]) => {
            let dry_run = b["dry_run"].as_bool();
            Some(match wake_device(ctx.db, &load_policy(ctx.db), udid, dry_run, &CurlHttp2Transport) {
                Ok(res) => Res::json(&json!({"ok": res.status < 300, "status": res.status, "apns_id": res.apns_id, "reason": res.reason, "dry_run": res.dry_run})),
                Err(e) => Res::err(400, &e),
            })
        }
        ("POST", ["api", "autopilot", "devices", udid, "command"]) => {
            let ctype = s(&b["command_type"]);
            if ctype.is_empty() { return Some(Res::err(400, "Give `command_type`.")); }
            let mut uuids = Vec::new();
            if ctype == "RemoteWake" {
                let wake_xml = build_ios_applock_wake_profile();
                uuids.push(enqueue_command(ctx.db, udid, "InstallProfile", &json!({"payload_xml": wake_xml})));
                uuids.push(enqueue_command(ctx.db, udid, "RemoveProfile", &json!({"identifier": IOS_APPLOCK_ID})));
            } else if ctype == "AutoPairIOS" {
                let cfg = crate::db::config::load_edge_config(ctx.db);
                let url = if cfg.enabled && !cfg.worker_url.is_empty() { cfg.worker_url } else { ctx.local.to_string() };
                let tok = std::fs::read_to_string(ctx.state.join("phone-token")).unwrap_or_default().trim().to_string();
                uuids.push(enqueue_command(ctx.db, udid, "ManagedAppConfig", &json!({"bundle_id": "app.hive.xctrunner", "url": url, "token": tok})));
            } else {
                uuids.push(enqueue_command(ctx.db, udid, &ctype, &b["params"]));
            }
            Some(Res::json(&json!({"ok": true, "command_uuids": uuids})))
        }
        ("POST", ["api", "autopilot", "santa", "allow-temp"]) => {
            let ident = s(&b["identifier"]);
            if ident.is_empty() { return Some(Res::err(400, "Give `identifier` (CDHash, SHA-256, SigningID, or TeamID).")); }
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
            Some(Res::json(&allow_santa_rule(ctx.db, &ident, rtype, policy, &cel, msg, ttl)))
        }
        _ => None,
    }
}
