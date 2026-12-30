use super::handle;
use super::parse::{classify_ext, is_media_name, parse_target_with_opts, preview_mime, url_encode, ParsedTarget};
use super::range::MEDIA_RANGE_CHUNK_BYTES;
use super::tests::{make_req, test_hive};
use crate::api::{handle as api_handle, new_token};
use crate::args;
use serde_json::{json, Value};

#[test]
fn preview_raw_serves_file_uri_work_png_cleanly() {
    let (hive, state) = test_hive("work-png");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let work_dir = state.join("work").join("3446-session");
    std::fs::create_dir_all(&work_dir).unwrap();
    let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01";
    let png_path = work_dir.join("render preview.png");
    std::fs::write(&png_path, png_bytes).unwrap();
    let file_uri = format!("file://{}?v=1", png_path.to_string_lossy().replace(' ', "%20"));

    let res = api_handle(&hive, make_req("/api/file-preview", &[("path", &file_uri), ("raw", "1")], &[("authorization", &auth)]));
    assert_eq!((res.status, res.ctype.as_str(), res.body.as_slice()), (200, "image/png", png_bytes));
    assert!(res.headers.iter().any(|(k, v)| k == "Content-Disposition" && v == "inline; filename=\"render preview.png\""));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn parse_target_strips_line_col_suffixes_and_classifies_new_extensions() {
    assert_eq!(parse_target_with_opts("gates.rs:440", true).unwrap(), ParsedTarget { path: "gates.rs".into(), anchor: Some("L440".into()) });
    assert_eq!(parse_target_with_opts("Exp 20/AUDIT.md:12:4", true).unwrap(), ParsedTarget { path: "Exp 20/AUDIT.md".into(), anchor: Some("L12".into()) });
    assert_eq!(parse_target_with_opts("./verify_all.sh:9", true).unwrap(), ParsedTarget { path: "verify_all.sh".into(), anchor: Some("L9".into()) });
    assert_eq!(parse_target_with_opts("C:\\repo\\main.rs:88:2", false).unwrap(), ParsedTarget { path: "C:\\repo\\main.rs".into(), anchor: Some("L88".into()) });
    for ext in ["lean", "rb", "php", "lua", "zig", "nix", "tex", "bib", "Makefile", "Dockerfile"] {
        assert_eq!(classify_ext(ext).map(|(k, _)| k), Some("code"), "expected code for {ext}");
    }
}

#[test]
fn preview_relative_project_base_dir_shallow_lookup_and_traversal_block() {
    let (hive, state) = test_hive("rel-proj");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let proj_dir = state.join("work").join("physics");
    let nested = proj_dir.join("Exp 20").join("AUDIT");
    let ignored = proj_dir.join("target").join("debug");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&ignored).unwrap();
    std::fs::write(proj_dir.join("ARCHITECTURE_OVERVIEW.md"), "# Architecture\n").unwrap();
    std::fs::write(proj_dir.join("Makefile"), "all:\n\techo hi\n").unwrap();
    std::fs::write(nested.join("Proof.lean"), "theorem t : True := trivial\n").unwrap();
    std::fs::write(ignored.join("hidden_build.rs"), "// skip target\n").unwrap();
    std::fs::write(state.join("hive.db"), "secret-db").unwrap();

    let r1 = api_handle(&hive, make_req("/api/file-preview", &[("path", "./ARCHITECTURE_OVERVIEW.md:1"), ("project", "physics")], &[("authorization", &auth)]));
    assert_eq!(r1.status, 200);
    let j1: Value = serde_json::from_slice(&r1.body).unwrap();
    assert_eq!((j1["kind"].as_str(), j1["anchor"].as_str(), j1["content"].as_str()), (Some("markdown"), Some("L1"), Some("# Architecture\n")));

    let r_mk = api_handle(&hive, make_req("/api/file-preview", &[("path", "Makefile"), ("project", "physics")], &[("authorization", &auth)]));
    assert_eq!(r_mk.status, 200);
    let j_mk: Value = serde_json::from_slice(&r_mk.body).unwrap();
    assert_eq!((j_mk["kind"].as_str(), j_mk["language"].as_str()), (Some("code"), Some("makefile")));

    let r2 = api_handle(&hive, make_req("/api/file-preview", &[("path", "Proof.lean:1:3"), ("project", "physics")], &[("authorization", &auth)]));
    assert_eq!(r2.status, 200);
    let j2: Value = serde_json::from_slice(&r2.body).unwrap();
    assert_eq!((j2["kind"].as_str(), j2["language"].as_str(), j2["anchor"].as_str()), (Some("code"), Some("lean"), Some("L1")));

    assert_eq!(api_handle(&hive, make_req("/api/file-preview", &[("path", "hidden_build.rs"), ("project", "physics")], &[("authorization", &auth)])).status, 404);
    let base_s = nested.to_string_lossy().to_string();
    assert_eq!(api_handle(&hive, make_req("/api/file-preview", &[("path", "Proof.lean"), ("base_dir", &base_s)], &[("authorization", &auth)])).status, 200);
    assert!(matches!(api_handle(&hive, make_req("/api/file-preview", &[("path", "../hive.db"), ("project", "physics")], &[("authorization", &auth)])).status, 400 | 403));
    assert!(matches!(api_handle(&hive, make_req("/api/file-preview", &[("path", "Exp 20/../../../hive.db"), ("project", "physics")], &[("authorization", &auth)])).status, 400 | 403));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn preview_classifies_media_and_supports_head_and_range_streaming() {
    let (hive, state) = test_hive("media-range");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    for (ext, kind, mime) in [
        ("mp4", "video", "video/mp4"), ("m4v", "video", "video/mp4"), ("mov", "video", "video/quicktime"),
        ("webm", "video", "video/webm"), ("ogv", "video", "video/ogg"), ("mp3", "audio", "audio/mpeg"),
        ("m4a", "audio", "audio/mp4"), ("wav", "audio", "audio/wav"), ("ogg", "audio", "audio/ogg"),
        ("flac", "audio", "audio/flac"), ("aac", "audio", "audio/aac"),
    ] {
        assert_eq!(classify_ext(ext).map(|(k, _)| k), Some(kind), "classify_ext({ext})");
        assert_eq!(preview_mime(&format!("sample.{ext}"), &[]), mime, "preview_mime({ext})");
    }

    let mp4 = state.join("demo.mp4");
    std::fs::write(&mp4, b"0123456789ABCDEF").unwrap();
    let mp4_s = mp4.to_string_lossy().to_string();

    let meta = api_handle(&hive, make_req("/api/file-preview", &[("path", &mp4_s)], &[("authorization", &auth)]));
    assert_eq!(meta.status, 200);
    let mj: Value = serde_json::from_slice(&meta.body).unwrap();
    assert_eq!((mj["kind"].as_str(), mj["size"].as_u64(), mj["content"].is_null()), (Some("video"), Some(16), true));
    assert_eq!(mj["raw_url"], format!("/api/file-preview/demo.mp4?path={}&raw=1", url_encode(&mp4_s)));
    assert_eq!(MEDIA_RANGE_CHUNK_BYTES, 4 * 1024 * 1024);
    assert!(is_media_name("clip.mp4") && is_media_name("voice.m4a") && !is_media_name("notes.md"));
    let named_raw = handle(&hive, &make_req("/api/file-preview/demo.mp4", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth)]));
    assert_eq!((named_raw.status, named_raw.ctype.as_str(), named_raw.body.as_slice()), (200, "video/mp4", &b"0123456789ABCDEF"[..]));
    std::fs::create_dir_all(state.join("files")).unwrap();
    std::fs::write(state.join("files").join("launch-demo.mp4"), b"0123456789ABCDEF").unwrap();
    let api_vid_j: Value = serde_json::from_slice(&api_handle(&hive, make_req("/api/file-preview", &[("path", "/api/files/launch-demo.mp4")], &[("authorization", &auth)])).body).unwrap();
    assert_eq!((api_vid_j["kind"].as_str(), api_vid_j["raw_url"].as_str()), (Some("video"), Some("/api/files/launch-demo.mp4")));

    let (big_mp4, big_len) = (state.join("big-demo.mp4"), MEDIA_RANGE_CHUNK_BYTES + 4096);
    std::fs::write(&big_mp4, vec![0x42u8; big_len as usize]).unwrap();
    let big_s = big_mp4.to_string_lossy().to_string();
    let unranged = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s), ("raw", "1")], &[("authorization", &auth)]));
    assert_eq!((unranged.status, unranged.body.len() as u64), (206, MEDIA_RANGE_CHUNK_BYTES));
    assert!(unranged.headers.contains(&("Content-Range".into(), format!("bytes 0-{}/{big_len}", MEDIA_RANGE_CHUNK_BYTES - 1))));
    let open_rng = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=1024-")]));
    assert_eq!((open_rng.status, open_rng.body.len() as u64), (206, MEDIA_RANGE_CHUNK_BYTES));
    assert!(open_rng.headers.contains(&("Content-Range".into(), format!("bytes 1024-{}/{big_len}", 1024 + MEDIA_RANGE_CHUNK_BYTES - 1))));
    let mut h_big = make_req("/api/file-preview", &[("path", &big_s), ("raw", "1")], &[("authorization", &auth)]);
    h_big.method = "HEAD".into();
    let hbr = api_handle(&hive, h_big);
    assert_eq!((hbr.status, hbr.body.len()), (200, 0));
    assert!(hbr.headers.contains(&("Content-Length".into(), big_len.to_string())));
    let dl_big = api_handle(&hive, make_req("/api/file-preview", &[("path", &big_s), ("raw", "1"), ("download", "1")], &[("authorization", &auth)]));
    assert_eq!((dl_big.status, dl_big.body.len() as u64), (200, big_len));

    let r206 = api_handle(&hive, make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=4-9")]));
    assert_eq!((r206.status, r206.ctype.as_str(), r206.body.as_slice()), (206, "video/mp4", &b"456789"[..]));
    assert!(r206.headers.contains(&("Content-Range".into(), "bytes 4-9/16".into())));
    assert!(r206.headers.contains(&("Accept-Ranges".into(), "bytes".into())));

    let r416 = api_handle(&hive, make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=20-25")]));
    assert_eq!(r416.status, 416);
    assert!(r416.headers.contains(&("Content-Range".into(), "bytes */16".into())));

    let mut h_full = make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth)]);
    h_full.method = "HEAD".into();
    let hr = api_handle(&hive, h_full);
    assert_eq!((hr.status, hr.ctype.as_str(), hr.body.len()), (200, "video/mp4", 0));
    assert!(hr.headers.contains(&("Content-Length".into(), "16".into())) && hr.headers.contains(&("Accept-Ranges".into(), "bytes".into())));

    let mut h_part = make_req("/api/file-preview", &[("path", &mp4_s), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=2-5")]);
    h_part.method = "HEAD".into();
    let hpr = api_handle(&hive, h_part);
    assert_eq!((hpr.status, hpr.body.len()), (206, 0));
    assert!(hpr.headers.contains(&("Content-Length".into(), "4".into())) && hpr.headers.contains(&("Content-Range".into(), "bytes 2-5/16".into())));

    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('mac-r','mac','Test Mac','','[]',?,'1','{}')", args!(crate::db::now()));
    let h_bg = hive.clone();
    let responder = std::thread::spawn(move || {
        for _ in 0..100 {
            if let Some(c) = h_bg.db.get("select id from calls where node='mac-r' and status='queued' order by id limit 1", &[]) {
                let payload = json!({ "data": hive_protocol::b64::encode(b"abcdefghij"), "name": "clip.mp4" });
                h_bg.db.run("update calls set status='done', result=? where id=?", args!(payload.to_string(), c["id"].clone()));
                h_bg.bump();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    let rem = api_handle(&hive, make_req("/api/file-preview", &[("path", "/Users/you/Movies/clip.mp4"), ("raw", "1")], &[("authorization", &auth), ("range", "bytes=3-6")]));
    responder.join().unwrap();
    assert_eq!((rem.status, rem.ctype.as_str(), rem.body.as_slice()), (206, "video/mp4", &b"defg"[..]));
    assert!(rem.headers.contains(&("Content-Range".into(), "bytes 3-6/10".into())));
    std::fs::remove_dir_all(state).ok();
}
