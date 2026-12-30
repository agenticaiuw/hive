use super::parse::{parse_target, should_trade_preview_key, ParsedTarget};
use super::resolve::s;
use super::security::check_security;
use super::MAX_TEXT_PREVIEW_BYTES;
use crate::api::{handle as api_handle, new_token};
use crate::{args, hive::Hive, http::Req};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) fn test_hive(tag: &str) -> (Arc<Hive>, PathBuf) {
    let state = std::env::temp_dir().join(format!("hive-fp-{tag}-{}-{}", std::process::id(), crate::api::random(4)));
    std::fs::create_dir_all(&state).unwrap();
    let db = crate::db::Db::open(":memory:");
    let hive = Hive::new(
        db,
        state.clone(),
        None,
        crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
        "test".into(),
        "http://127.0.0.1:8790".into(),
    );
    (hive, state)
}

pub(super) fn make_req(path: &str, query: &[(&str, &str)], headers: &[(&str, &str)]) -> Req {
    Req {
        method: "GET".into(),
        path: path.into(),
        query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        body: vec![],
        peer: "127.0.0.1".into(),
    }
}

#[test]
fn parse_target_strips_schemes_decodes_and_extracts_anchor() {
    assert_eq!(parse_target("file:///var/lib/hive/work/1891/design/GUIDE.md#L10-L20").unwrap(), ParsedTarget { path: "/var/lib/hive/work/1891/design/GUIDE.md".into(), anchor: Some("L10-L20".into()) });
    assert_eq!(parse_target("file://localhost/Users/you/my%20doc.md#overview").unwrap(), ParsedTarget { path: "/Users/you/my doc.md".into(), anchor: Some("overview".into()) });
    assert_eq!(parse_target("hive:///Users/you/my%20shot%20(1).png").unwrap(), ParsedTarget { path: "/Users/you/my shot (1).png".into(), anchor: None });
    assert_eq!(parse_target("hive://file?path=%2FUsers%2Fyou%2Fnotes%20c%2B%2B.md%23L42&open=1").unwrap(), ParsedTarget { path: "/Users/you/notes c++.md".into(), anchor: Some("L42".into()) });
    assert_eq!(parse_target("/api/files/9003#page=2").unwrap(), ParsedTarget { path: "/api/files/9003".into(), anchor: Some("page=2".into()) });
    assert!(parse_target("").is_err());
    assert!(parse_target("relative/path.md").is_err());
    assert!(parse_target("/tmp/bad\0file.txt").is_err());
    assert!(parse_target("/tmp/bad%00file.txt").is_err());
}

#[test]
fn security_blocks_sensitive_and_traversal_paths() {
    for blocked in [
        "/var/lib/hive/hive.db", "/var/lib/hive/hive.db-wal", "/var/lib/hive/hive.db-shm",
        "/var/lib/hive/work/../hive.db", "/Users/you/.ssh/id_ed25519", "/Users/you/.ssh/id_rsa",
        "/Users/you/.ssh/authorized_keys", "/root/.ssh/hive-github", "/var/lib/hive/creds.json",
        "/var/lib/hive/tokens/session.json", "/opt/project/.env", "/opt/project/.env.local",
        "/proc/self/environ", "/sys/kernel/notes", "/dev/null",
    ] {
        assert!(matches!(check_security(blocked), Err((403, _))), "expected 403 for {blocked}");
    }
    assert!(matches!(check_security("/api/files/../hive.db"), Err((400, _))));
    assert!(matches!(check_security("/api/files/.hidden"), Err((400, _))));
    assert!(check_security("/var/lib/hive/work/1891/GUIDE.md").is_ok());
    assert!(check_security("/opt/project/.env.example").is_ok());
    assert!(check_security("/api/files/42").is_ok());
}

#[test]
fn preview_local_markdown_code_binary_raw_and_key_auth() {
    let (hive, state) = test_hive("local");
    let tok = new_token(&hive, "test");
    let auth = format!("Bearer {tok}");

    let md_path = state.join("GUIDE.md");
    std::fs::write(&md_path, "# Hello\n\nSee [schema](schema.sql).\n").unwrap();
    let sql_path = state.join("schema.sql");
    std::fs::write(&sql_path, "SELECT 1;\n").unwrap();
    let bin_path = state.join("blob.dat");
    std::fs::write(&bin_path, [0x00u8, 0xFF, 0x80, 0xFE, 0x00]).unwrap();
    let utf8_no_ext = state.join("README");
    std::fs::write(&utf8_no_ext, "Plain text without extension.\n").unwrap();

    let md_arg = format!("file://{}#L1-L3", md_path.to_string_lossy());
    let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_arg)], &[("authorization", &auth)]));
    assert_eq!(res.status, 200);
    let j: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((&j["ok"], j["kind"].as_str(), j["language"].as_str(), j["source"].as_str(), j["name"].as_str(), j["ext"].as_str(), j["anchor"].as_str(), &j["truncated"]), (&json!(true), Some("markdown"), Some("markdown"), Some("server"), Some("GUIDE.md"), Some("md"), Some("L1-L3"), &json!(false)));
    assert!(j["content"].as_str().unwrap().contains("# Hello"));
    assert!(j["raw_url"].as_str().unwrap().starts_with("/api/file-preview?path="));

    let md_s = md_path.to_string_lossy().to_string();
    let raw_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s), ("raw", "1")], &[("authorization", &auth)]));
    assert_eq!((raw_res.status, raw_res.ctype.as_str()), (200, "text/markdown; charset=utf-8"));
    assert!(raw_res.headers.iter().any(|(k, v)| k == "Content-Disposition" && v == "inline; filename=\"GUIDE.md\""));
    assert_eq!(String::from_utf8_lossy(&raw_res.body), "# Hello\n\nSee [schema](schema.sql).\n");

    let dl_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s), ("raw", "1"), ("download", "1")], &[("authorization", &auth)]));
    assert_eq!(dl_res.status, 200);
    assert!(dl_res.headers.iter().any(|(k, v)| k == "Content-Disposition" && v == "attachment; filename=\"GUIDE.md\""));

    let key_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s), ("project", "demo"), ("key", &tok)], &[]));
    assert_eq!(key_res.status, 302);
    let loc = key_res.headers.iter().find(|(k, _)| k == "Location").map(|(_, v)| v.as_str()).unwrap_or("");
    assert!(loc.starts_with("/api/file-preview?") && loc.contains("project=demo") && loc.contains("path=") && !loc.contains("key="));
    assert!(key_res.headers.iter().any(|(k, v)| k == "Set-Cookie" && v.contains("HttpOnly")));
    assert!(should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s), ("key", &tok)], &[])));
    assert!(!should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s), ("raw", "1"), ("key", &tok)], &[]))
        && !should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s), ("raw", "true")], &[]))
        && !should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s)], &[("range", "bytes=0-1")]))
        && !should_trade_preview_key(&make_req("/api/file-preview", &[("path", &md_s)], &[("authorization", &auth)])));

    let sql_s = sql_path.to_string_lossy().to_string();
    let sql_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", &sql_s)], &[("authorization", &auth)])).body).unwrap();
    assert_eq!((sql_j["kind"].as_str(), sql_j["language"].as_str()), (Some("code"), Some("sql")));

    let bin_s = bin_path.to_string_lossy().to_string();
    let bin_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", &bin_s)], &[("authorization", &auth)])).body).unwrap();
    assert_eq!((bin_j["kind"].as_str(), bin_j["content"].is_null()), (Some("binary"), true));

    let txt_s = utf8_no_ext.to_string_lossy().to_string();
    let txt_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", &txt_s)], &[("authorization", &auth)])).body).unwrap();
    assert_eq!((txt_j["kind"].as_str(), txt_j["content"].as_str()), (Some("text"), Some("Plain text without extension.\n")));

    let miss = api_handle(&hive, make_req("/api/file-preview", &[("path", "/tmp/definitely-does-not-exist-hive-fp.md")], &[("authorization", &auth)]));
    assert_eq!(miss.status, 404);
    let miss_j: Value = serde_json::from_slice(&miss.body).unwrap();
    assert_eq!(miss_j["path"], "/tmp/definitely-does-not-exist-hive-fp.md");
    assert!(miss_j["error"].as_str().unwrap().contains("File not found"));

    for secret in ["/var/lib/hive/hive.db", "/Users/you/.ssh/id_ed25519", "/opt/app/.env"] {
        assert_eq!(api_handle(&hive, make_req("/api/file-preview", &[("path", secret)], &[("authorization", &auth)])).status, 403, "expected 403 for {secret}");
    }
    assert_eq!(api_handle(&hive, make_req("/api/file-preview", &[("path", &md_s)], &[])).status, 401);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn preview_resolves_api_files_by_id_and_direct_filename() {
    let (hive, state) = test_hive("api-files");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let saved = hive.save_file("report.md", b"# Saved Report\n", "dashboard");
    assert!(saved.is_file());
    let fid = hive.db.get("select id from files order by id desc limit 1", &[]).unwrap()["id"].as_i64().unwrap();
    let api_path = format!("/api/files/{fid}");
    let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &api_path)], &[("authorization", &auth)]));
    assert_eq!(res.status, 200);
    let j: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((j["source"].as_str(), j["name"].as_str(), j["kind"].as_str(), j["content"].as_str(), j["raw_url"].as_str()), (Some("files"), Some("report.md"), Some("markdown"), Some("# Saved Report\n"), Some(api_path.as_str())));

    let direct_name = "direct-note.txt";
    std::fs::write(state.join("files").join(direct_name), b"Direct note body").unwrap();
    let direct_res = api_handle(&hive, make_req("/api/file-preview", &[("path", &format!("/api/files/{direct_name}"))], &[("authorization", &auth)]));
    assert_eq!(direct_res.status, 200);
    let dj: Value = serde_json::from_slice(&direct_res.body).unwrap();
    assert_eq!((dj["source"].as_str(), dj["kind"].as_str(), dj["content"].as_str(), dj["raw_url"].as_str()), (Some("files"), Some("text"), Some("Direct note body"), Some("/api/files/direct-note.txt")));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn preview_truncates_large_utf8_files_cleanly_at_char_boundary() {
    let (hive, state) = test_hive("trunc");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let big_path = state.join("big.txt");
    let content = "é".repeat((MAX_TEXT_PREVIEW_BYTES / 2) + 50);
    std::fs::write(&big_path, content.as_bytes()).unwrap();
    let big_s = big_path.to_string_lossy().to_string();
    let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s)], &[("authorization", &auth)]));
    assert_eq!(res.status, 200);
    let j: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((j["kind"].as_str(), &j["truncated"]), (Some("text"), &json!(true)));
    assert!(j["size"].as_u64().unwrap() > MAX_TEXT_PREVIEW_BYTES as u64);
    let got = j["content"].as_str().unwrap();
    assert!(got.len() <= MAX_TEXT_PREVIEW_BYTES && !got.contains('\u{FFFD}'));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn preview_falls_back_to_online_mac_node_when_missing_on_server() {
    let (hive, state) = test_hive("remote-mac");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('mac-1','mac','Test Mac','','[]',?,'1','{}')", args!(crate::db::now()));
    let h_bg = hive.clone();
    let responder = std::thread::spawn(move || {
        for _ in 0..100 {
            if let Some(c) = h_bg.db.get("select id, tool, args from calls where node='mac-1' and status='queued' order by id limit 1", &[]) {
                assert_eq!(s(&c["tool"]), "mac_get_file");
                let payload = json!({ "data": hive_protocol::b64::encode(b"# From Mac\n"), "name": "notes.md" });
                h_bg.db.run("update calls set status='done', result=? where id=?", args!(payload.to_string(), c["id"].clone()));
                h_bg.bump();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    let res = api_handle(&hive, make_req("/api/file-preview", &[("path", "/Users/you/Desktop/notes.md")], &[("authorization", &auth)]));
    responder.join().unwrap();
    assert_eq!(res.status, 200);
    let j: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((j["source"].as_str(), j["kind"].as_str(), j["name"].as_str(), j["content"].as_str()), (Some("mac"), Some("markdown"), Some("notes.md"), Some("# From Mac\n")));
    std::fs::remove_dir_all(state).ok();
}
