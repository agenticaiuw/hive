//! Public Apple MDM/DDM, North Pole Security Santa Sync, and self-hosted CRX3 routes.

use super::profiles::{
    build_crx_updates_xml, build_ddm_activation, build_ddm_safari_declaration,
    build_mdm_command_plist, hex_short, plist_extract,
};
use super::{db_upsert_device, ensure_crx3, load_config, s};
use crate::args;
use crate::db::{now, Db};
use crate::http::{Req, Res};
use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

fn decode_maybe_compressed(headers: &std::collections::HashMap<String, String>, body: &[u8]) -> Vec<u8> {
    if body.is_empty() { return Vec::new(); }
    let enc = headers.get("content-encoding").map(|v| v.to_ascii_lowercase()).unwrap_or_default();
    let mut out = Vec::new();
    if enc.contains("gzip") && GzDecoder::new(body).read_to_end(&mut out).is_ok() { return out; }
    if enc.contains("deflate") {
        if ZlibDecoder::new(body).read_to_end(&mut out).is_ok() { return out; }
        out.clear();
        if DeflateDecoder::new(body).read_to_end(&mut out).is_ok() { return out; }
    }
    body.to_vec()
}

pub fn handle_public(db: &Db, state: &Path, repo: Option<&Path>, req: &Req, parts: &[&str]) -> Option<Res> {
    let m = req.method.as_str();
    match (m, parts) {
        // --- Apple MDM Check-in & Connect ---
        ("PUT" | "POST", ["mdm", "checkin"]) => {
            let xml = String::from_utf8_lossy(&req.body);
            let msg_type = plist_extract(&xml, "MessageType", "string").unwrap_or_default();
            let udid = plist_extract(&xml, "UDID", "string").unwrap_or_default();
            if udid.is_empty() { return Some(Res::err(400, "Missing UDID in MDM check-in.")); }
            let ts = now();
            match msg_type.as_str() {
                "Authenticate" => {
                    let name = plist_extract(&xml, "DeviceName", "string").unwrap_or_else(|| "Apple Device".into());
                    let os = plist_extract(&xml, "OSVersion", "string").unwrap_or_default();
                    let platform = if xml.contains("Mac") || xml.contains("macOS") { "macOS" } else { "iOS" };
                    db_upsert_device(db, &udid, &name, platform, &os, ts);
                }
                "TokenUpdate" => {
                    let push_magic = plist_extract(&xml, "PushMagic", "string").unwrap_or_default();
                    let topic = plist_extract(&xml, "Topic", "string").unwrap_or_default();
                    let token = plist_extract(&xml, "Token", "data").unwrap_or_default();
                    db.run("update mdm_devices set push_magic=?, topic=?, token_b64=?, last_seen=? where udid=?", args!(push_magic, topic, token, ts, udid));
                }
                "CheckOut" => {
                    db.run("update mdm_devices set enrolled=0, last_seen=? where udid=?", args!(ts, udid));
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
            if !udid.is_empty() { db.run("update mdm_devices set last_seen=? where udid=?", args!(now(), udid)); }
            if !cmd_uuid.is_empty() && !status.is_empty() {
                let st = match status.as_str() { "Acknowledged" => "acked", "Error" | "CommandFormatError" => "error", _ => "sent" };
                db.run("update mdm_commands set status=?, result=?, updated=? where uuid=?", args!(st, xml.chars().take(4000).collect::<String>(), now(), cmd_uuid));
            }
            if let Some(next) = db.get("select uuid, command_type, payload_json from mdm_commands where udid=? and status='queued' order by id asc limit 1", args!(udid)) {
                let (uuid, ctype) = (s(&next["uuid"]), s(&next["command_type"]));
                let params: Value = serde_json::from_str(&s(&next["payload_json"])).unwrap_or(json!({}));
                db.run("update mdm_commands set status='sent', updated=? where uuid=?", args!(now(), uuid));
                return Some(Res::new(200, "application/xml; charset=utf-8", build_mdm_command_plist(&uuid, &ctype, &params)));
            }
            Some(Res::new(200, "application/xml; charset=utf-8", ""))
        }

        // --- Apple Declarative Device Management (DDM) JSON Endpoints ---
        ("GET", ["mdm", "ddm", "tokens"]) => {
            let cfg = load_config(db);
            let (safari, act) = (build_ddm_safari_declaration(&cfg.team_id), build_ddm_activation(&cfg.team_id));
            let tok = hex_short(&format!("{}:{}", safari["ServerToken"], act["ServerToken"]));
            Some(Res::json(&json!({ "SyncTokens": { "Timestamp": format!("{}", now() / 1000), "DeclarationsToken": tok } })))
        }
        ("GET", ["mdm", "ddm", "declaration-items"]) => {
            let cfg = load_config(db);
            let (safari, act) = (build_ddm_safari_declaration(&cfg.team_id), build_ddm_activation(&cfg.team_id));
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
        ("GET", ["mdm", "ddm", "declaration", "activation", _]) => Some(Res::json(&build_ddm_activation(&load_config(db).team_id))),
        ("GET", ["mdm", "ddm", "declaration", "configuration", _]) => Some(Res::json(&build_ddm_safari_declaration(&load_config(db).team_id))),
        ("PUT" | "POST", ["mdm", "ddm", "status"]) => {
            let b = req.json();
            db.run("insert into santa_events(machine_id, kind, detail, at) values('ddm', 'ddm_status', ?, ?)", args!(b.to_string().chars().take(2000).collect::<String>(), now()));
            Some(Res::new(204, "application/json", ""))
        }

        // --- North Pole Security Santa Sync (FAA + CEL + Telemetry) ---
        ("POST", ["santa", "preflight", machine_id]) => {
            let raw = decode_maybe_compressed(&req.headers, &req.body);
            let b: Value = serde_json::from_slice(&raw).unwrap_or(json!({}));
            db.run("insert into santa_events(machine_id, kind, detail, at) values(?, 'preflight', ?, ?)", args!(*machine_id, format!("{} {}", s(&b["hostname"]), s(&b["santa_version"])).trim().to_string(), now()));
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
            let cfg = load_config(db);
            let ts = now();
            db.run("delete from santa_rules where expires_at > 0 and expires_at < ?", args!(ts));
            let mut rules: Vec<Value> = Vec::new();
            if !cfg.team_id.is_empty() {
                rules.push(json!({ "identifier": cfg.team_id, "policy": "ALLOWLIST", "rule_type": "TEAMID", "custom_msg": "Hive signed binary" }));
            }
            for r in db.all("select identifier, rule_type, policy, cel_expr, custom_msg from santa_rules order by id asc", &[]) {
                let mut item = json!({ "identifier": s(&r["identifier"]), "rule_type": s(&r["rule_type"]), "policy": s(&r["policy"]) });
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
            Some(Res::json(&json!({ "rules": rules, "file_access_watch_items": watch_items })))
        }
        ("POST", ["santa", "eventupload", machine_id]) => {
            let raw = decode_maybe_compressed(&req.headers, &req.body);
            let b: Value = serde_json::from_slice(&raw).unwrap_or(json!({}));
            let events = b["events"].as_array().cloned().unwrap_or_default();
            for ev in events.iter().take(50) {
                let detail = format!("{} ({})", s(&ev["file_path"]), s(&ev["decision"]));
                db.run("insert into santa_events(machine_id, kind, detail, at) values(?, 'exec', ?, ?)", args!(*machine_id, detail, now()));
            }
            Some(Res::json(&json!({"ok": true, "recorded": events.len()})))
        }
        ("POST", ["santa", "postflight", _machine_id]) => Some(Res::json(&json!({"ok": true}))),

        // --- Self-Hosted CRX3 Extension Distribution ---
        ("GET", ["ext", "updates.xml"]) => {
            let cfg = load_config(db);
            let host = if cfg.server_host.is_empty() { "127.0.0.1:8790" } else { &cfg.server_host };
            match ensure_crx3(db, state, repo, Some(host)) {
                Ok((_, ext_id, ver)) => Some(Res::new(200, "application/xml; charset=utf-8", build_crx_updates_xml(host, &ext_id, &ver))),
                Err(e) => Some(Res::err(503, &e)),
            }
        }
        ("GET", ["ext", "hive.crx"]) => match ensure_crx3(db, state, repo, None) {
            Ok((bytes, _, _)) => Some(Res::new(200, "application/x-chrome-extension", bytes)),
            Err(e) => Some(Res::err(503, &e)),
        },
        _ => None,
    }
}
