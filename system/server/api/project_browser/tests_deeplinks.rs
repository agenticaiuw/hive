//! Unit tests for `hive://` deep-link backend APIs: commit diff, direct memory CRUD,
//! hydrated single object, and direct subagent lookup.

use super::*;
use crate::api::{handle as api_handle, new_token};
use crate::http::Req;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn mk_hive(tag: &str) -> (Arc<Hive>, PathBuf) {
    let state = std::env::temp_dir().join(format!("hive-dl-{tag}-{}-{}", std::process::id(), crate::api::random(4)));
    std::fs::create_dir_all(&state).unwrap();
    (Hive::new(crate::db::Db::open(":memory:"), state.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into()), state)
}

fn req(method: &str, path: &str, query: &[(&str, &str)], auth: &str, body: Value) -> Req {
    Req {
        method: method.into(),
        path: path.into(),
        query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        headers: vec![("authorization".into(), auth.into()), ("content-type".into(), "application/json".into())].into_iter().collect(),
        body: if body.is_null() { vec![] } else { body.to_string().into_bytes() },
        peer: "127.0.0.1".into(),
    }
}

fn git_ok(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_git_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git_ok(dir, &["init", "-b", "main"]);
    git_ok(dir, &["config", "user.email", "dev@example.com"]);
    git_ok(dir, &["config", "user.name", "Dev Author"]);
}

#[test]
fn commit_diff_api_resolves_project_and_global_shas_validates_and_filters_sensitive_files() {
    let (hive, state) = mk_hive("commit-diff");
    let auth = format!("Bearer {}", new_token(&hive, "test"));

    let repo_dir = state.join("work").join("demo");
    init_git_repo(&repo_dir);
    std::fs::create_dir_all(repo_dir.join("src")).unwrap();
    std::fs::write(repo_dir.join("src/a.rs"), "pub fn hi() -> i32 { 1 }\n").unwrap();
    std::fs::write(repo_dir.join(".env"), "API_KEY=super_secret_value\n").unwrap();
    std::fs::write(repo_dir.join("asset.bin"), [0u8, 1, 2, 0, 255, 42]).unwrap();
    git_ok(&repo_dir, &["add", "."]);
    git_ok(&repo_dir, &["commit", "-m", "initial commit\n\nDetailed body text."]);
    let sha1 = git_ok(&repo_dir, &["rev-parse", "HEAD"]);

    std::fs::write(repo_dir.join("src/a.rs"), "pub fn hi() -> i32 {\n    42\n}\n").unwrap();
    git_ok(&repo_dir, &["add", "src/a.rs"]);
    git_ok(&repo_dir, &["commit", "-m", "return answer"]);
    let sha2 = git_ok(&repo_dir, &["rev-parse", "HEAD"]);

    // Commit 3: rename + >64 KB file to exercise `R` (`old_path`) and per-file diff truncation
    git_ok(&repo_dir, &["mv", "src/a.rs", "src/b.rs"]);
    let big_lines = (0..1800).map(|i| format!("line-{i:04}-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx")).collect::<Vec<_>>().join("\n");
    std::fs::write(repo_dir.join("big.txt"), format!("{big_lines}\n")).unwrap();
    git_ok(&repo_dir, &["add", "."]);
    git_ok(&repo_dir, &["commit", "-m", "rename and add large file"]);
    let sha3 = git_ok(&repo_dir, &["rev-parse", "HEAD"]);

    // Second repo registered only in DB `projects.path` (not under state/work)
    let ext_repo = state.join("external-repo");
    init_git_repo(&ext_repo);
    std::fs::write(ext_repo.join("README.md"), "# External\n").unwrap();
    git_ok(&ext_repo, &["add", "README.md"]);
    git_ok(&ext_repo, &["commit", "-m", "add readme"]);
    let ext_sha = git_ok(&ext_repo, &["rev-parse", "HEAD"]);
    ops::upsert_project_full(&hive, Actor::owner(), "ext-proj", "External", "", None, (Some(&ext_repo.to_string_lossy()), None)).unwrap();

    // 1. Project-scoped commit diff (normal commit)
    let r2 = api_handle(&hive, req("GET", &format!("/api/projects/demo/commits/{}", &sha2[..8]), &[], &auth, Value::Null));
    assert_eq!(r2.status, 200);
    let j2: Value = serde_json::from_slice(&r2.body).unwrap();
    assert_eq!((j2["ok"].as_bool(), j2["project"].as_str(), j2["sha"].as_str(), j2["subject"].as_str()), (Some(true), Some("demo"), Some(sha2.as_str()), Some("return answer")));
    assert_eq!((j2["author"].as_str(), j2["author_email"].as_str()), (Some("Dev Author"), Some("dev@example.com")));
    assert!(j2["authored_at"].as_i64().unwrap_or(0) > 1_000_000_000_000);
    assert_eq!(j2["parents"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>(), vec![sha1.as_str()]);
    assert_eq!((j2["stats"]["files"].as_u64(), j2["stats"]["added"].as_u64(), j2["stats"]["removed"].as_u64()), (Some(1), Some(3), Some(1)));
    let f0 = &j2["files"][0];
    assert_eq!((f0["path"].as_str(), f0["status"].as_str(), f0["binary"].as_bool(), f0["truncated"].as_bool()), (Some("src/a.rs"), Some("M"), Some(false), Some(false)));
    assert!(s(&f0["diff"]).contains("+    42") && s(&f0["diff"]).contains("-pub fn hi() -> i32 { 1 }"));

    // 1b. Rename (`old_path`) and per-file 64 KB diff truncation
    let r3 = api_handle(&hive, req("GET", &format!("/api/projects/demo/commits/{}", &sha3[..8]), &[], &auth, Value::Null));
    assert_eq!(r3.status, 200);
    let j3: Value = serde_json::from_slice(&r3.body).unwrap();
    let f3 = j3["files"].as_array().unwrap();
    let ren = f3.iter().find(|f| s(&f["path"]) == "src/b.rs").unwrap();
    assert_eq!((ren["status"].as_str(), ren["old_path"].as_str()), (Some("R"), Some("src/a.rs")));
    let big = f3.iter().find(|f| s(&f["path"]) == "big.txt").unwrap();
    assert_eq!((big["status"].as_str(), big["truncated"].as_bool(), big["binary"].as_bool()), (Some("A"), Some(true), Some(false)));
    assert!(s(&big["diff"]).len() <= 64 * 1024 && !s(&big["diff"]).is_empty());

    // 2. Root commit: skips sensitive `.env`, marks `asset.bin` binary
    let r1 = api_handle(&hive, req("GET", &format!("/api/projects/demo/commits/{sha1}"), &[], &auth, Value::Null));
    assert_eq!(r1.status, 200);
    let j1: Value = serde_json::from_slice(&r1.body).unwrap();
    assert_eq!((j1["subject"].as_str(), j1["body"].as_str()), (Some("initial commit"), Some("Detailed body text.")));
    assert!(j1["parents"].as_array().unwrap().is_empty());
    let f1 = j1["files"].as_array().unwrap();
    assert!(!f1.iter().any(|f| s(&f["path"]).contains(".env")), ".env must be filtered: {f1:?}");
    assert!(!String::from_utf8_lossy(&r1.body).contains("super_secret_value"));
    assert_eq!(j1["stats"]["files"].as_u64(), Some(2));
    let bin = f1.iter().find(|f| s(&f["path"]) == "asset.bin").unwrap();
    assert_eq!((bin["binary"].as_bool(), s(&bin["diff"]).as_str()), (Some(true), ""));

    // 3. Global `/api/commits/:sha` auto-scans DB projects.path and optional `?project=`
    let rext = api_handle(&hive, req("GET", &format!("/api/commits/{}", &ext_sha[..10]), &[], &auth, Value::Null));
    assert_eq!(rext.status, 200);
    let jext: Value = serde_json::from_slice(&rext.body).unwrap();
    assert_eq!((jext["project"].as_str(), jext["sha"].as_str()), (Some("ext-proj"), Some(ext_sha.as_str())));
    let rqp = api_handle(&hive, req("GET", &format!("/api/commits/{}", &sha2[..7]), &[("project", "demo")], &auth, Value::Null));
    assert_eq!(rqp.status, 200);

    // 4. Security: flag injection / invalid SHA -> 400; unknown SHA -> 404
    for bad in ["--stat", "--exec=id", "abc", "zzzzzz", "12345678901234567890123456789012345678901"] {
        assert_eq!(api_handle(&hive, req("GET", &format!("/api/projects/demo/commits/{bad}"), &[], &auth, Value::Null)).status, 400, "bad sha {bad}");
        assert_eq!(api_handle(&hive, req("GET", &format!("/api/commits/{bad}"), &[], &auth, Value::Null)).status, 400, "bad global sha {bad}");
    }
    assert_eq!(api_handle(&hive, req("GET", "/api/projects/demo/commits/deadbeef1234", &[], &auth, Value::Null)).status, 404);
    assert_eq!(api_handle(&hive, req("GET", "/api/commits/deadbeef1234", &[], &auth, Value::Null)).status, 404);

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn memory_direct_crud_and_hydrated_single_object_round_trip() {
    let (hive, state) = mk_hive("mem-obj");
    let auth = format!("Bearer {}", new_token(&hive, "test"));

    // Create a contact memory and verify GET / PUT / PATCH / DELETE (soft + hard)
    let saved = crate::db::memory::save_contact(&hive.db, &json!({"name": "Jordan Lee", "relation": "Designer", "email": "jordan@example.com", "phone": "555-0100", "org": "Studio", "notes": "Prefers async"})).unwrap();
    let mid = saved["id"].as_i64().unwrap();

    let g1 = api_handle(&hive, req("GET", &format!("/api/memory/{mid}"), &[], &auth, Value::Null));
    assert_eq!(g1.status, 200);
    let jg: Value = serde_json::from_slice(&g1.body).unwrap();
    assert_eq!((jg["ok"].as_bool(), jg["item"]["id"].as_i64(), jg["item"]["tier"].as_str(), jg["item"]["key"].as_str()), (Some(true), Some(mid), Some("contact"), Some("Jordan Lee")));
    assert_eq!((jg["item"]["org"].as_str(), jg["item"]["email"].as_str(), jg["item"]["phone"].as_str()), (Some("Studio"), Some("jordan@example.com"), Some("555-0100")));
    assert!(jg["item"]["updated"].as_i64().unwrap_or(0) > 0 && jg["item"]["at"].as_i64().unwrap_or(0) > 0);
    assert_eq!(api_handle(&hive, req("GET", "/api/memory/999999", &[], &auth, Value::Null)).status, 404);

    let p1 = api_handle(&hive, req("PUT", &format!("/api/memory/{mid}"), &[], &auth, json!({"value": "Prefers short notes", "category": "design", "org": "Design Lab"})));
    assert_eq!(p1.status, 200);
    let jp: Value = serde_json::from_slice(&p1.body).unwrap();
    assert_eq!((jp["ok"].as_bool(), jp["item"]["value"].as_str(), jp["item"]["category"].as_str(), jp["item"]["org"].as_str()), (Some(true), Some("Prefers short notes"), Some("design"), Some("Design Lab")));

    let p2 = api_handle(&hive, req("PATCH", &format!("/api/memory/{mid}"), &[], &auth, json!({"email": "new@example.com"})));
    assert_eq!(p2.status, 200);
    assert_eq!(serde_json::from_slice::<Value>(&p2.body).unwrap()["item"]["email"].as_str(), Some("new@example.com"));

    let bad_sec = api_handle(&hive, req("PUT", &format!("/api/memory/{mid}"), &[], &auth, json!({"value": "sk-live-secret1234567890"})));
    assert_eq!(bad_sec.status, 400);

    let d_soft = api_handle(&hive, req("DELETE", &format!("/api/memory/{mid}"), &[], &auth, Value::Null));
    assert_eq!(d_soft.status, 200);
    let jds: Value = serde_json::from_slice(&d_soft.body).unwrap();
    assert_eq!((jds["ok"].as_bool(), jds["id"].as_i64()), (Some(true), Some(mid)));
    let g_arch: Value = serde_json::from_slice(&api_handle(&hive, req("GET", &format!("/api/memory/{mid}"), &[], &auth, Value::Null)).body).unwrap();
    assert!(g_arch["item"]["archived_at"].as_i64().unwrap_or(0) > 0);

    let d_hard = api_handle(&hive, req("DELETE", &format!("/api/memory/{mid}"), &[("hard", "1")], &auth, Value::Null));
    assert_eq!(d_hard.status, 200);
    assert_eq!(api_handle(&hive, req("GET", &format!("/api/memory/{mid}"), &[], &auth, Value::Null)).status, 404);

    // Hydrated single object `GET /api/objects/:id`
    let post_obj = api_handle(&hive, req("POST", "/api/objects", &[], &auth, json!({"kind": "note", "scope": "project:demo", "title": "Architecture Note", "data": {"owner": "team", "priority": 1}, "view_html": "<div>Preview</div>"})));
    assert_eq!(post_obj.status, 200);
    let oid = serde_json::from_slice::<Value>(&post_obj.body).unwrap()["id"].as_i64().unwrap();
    let get_obj = api_handle(&hive, req("GET", &format!("/api/objects/{oid}"), &[], &auth, Value::Null));
    assert_eq!(get_obj.status, 200);
    let jo: Value = serde_json::from_slice(&get_obj.body).unwrap();
    assert!(jo["data"].is_object(), "GET /api/objects/:id must return parsed data object: {jo}");
    assert_eq!((jo["data"]["owner"].as_str(), jo["data"]["priority"].as_i64(), jo["has_view"].as_bool()), (Some("team"), Some(1), Some(true)));
    assert!(!s(&jo["summary"]).is_empty() && jo.get("view_html").is_none());

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn direct_subagent_lookup_resolves_task_agent_and_inner_uuid_without_parent_tid() {
    let (hive, state) = mk_hive("subagent-direct");
    let auth = format!("Bearer {}", new_token(&hive, "test"));

    let parent_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','worker','lead','working','gpt-5','high',1,1)", &[]);
    let parent_tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'demo','Parent Lead','Build feature','working',?,1,1)", args!(parent_aid));

    // 1. Child task subagent (`task-<cid>`, `task:<cid>`, numeric `<cid>`)
    let child_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','subagent','child-w','done','gpt-5-mini','low',2,2)", &[]);
    let child_req = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(2,'mac','','Audit API',?,'planned','demo')", args!(json!({"parent_task_id": parent_tid}).to_string()));
    let child_tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,at,updated) values(?,'demo','API Auditor','Audit API','done',?,'All routes checked',2,3)", args!(child_req, child_aid));
    hive.log(child_aid, child_tid, child_req, "agent", "Verified all endpoints.");

    for raw_id in [format!("task-{child_tid}"), format!("task:{child_tid}"), child_tid.to_string()] {
        let res = api_handle(&hive, req("GET", &format!("/api/subagents/{raw_id}"), &[], &auth, Value::Null));
        assert_eq!(res.status, 200, "failed for {raw_id}");
        let j: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!((j["id"].as_str(), j["task_id"].as_i64(), j["parent_task_id"].as_i64(), j["project"].as_str()), (Some(raw_id.as_str()), Some(child_tid), Some(parent_tid), Some("demo")));
        assert_eq!((j["subagent"]["model"].as_str(), j["subagent"]["effort"].as_str()), (Some("gpt-5-mini"), Some("low")));
        assert!(j["log"].as_array().unwrap().iter().any(|r| s(&r["text"]).contains("Verified all endpoints")));
    }

    // 2. Agent subagent (`agent-<aid>`)
    let r_ag = api_handle(&hive, req("GET", &format!("/api/subagents/agent-{child_aid}"), &[], &auth, Value::Null));
    assert_eq!(r_ag.status, 200);
    let jag: Value = serde_json::from_slice(&r_ag.body).unwrap();
    assert_eq!((jag["id"].as_str(), jag["task_id"].as_i64(), jag["agent_id"].as_i64(), jag["project"].as_str()), (Some(format!("agent-{child_aid}").as_str()), Some(child_tid), Some(child_aid), Some("demo")));
    assert!(jag["log"].as_array().unwrap().iter().any(|r| s(&r["text"]).contains("Verified all endpoints")));

    // 3. Inner UUID subagent (resolved via `log` where `who='subagent'`)
    let uuid = "7b3c9e10-4a12-4f90-a111-223344556677";
    hive.log(parent_aid, parent_tid, 0, "subagent", &json!({"id": uuid, "name": "Schema Checker", "status": "done", "prompt": "Validate response schemas", "summary": "All schemas match"}).to_string());
    let r_in = api_handle(&hive, req("GET", &format!("/api/subagents/{uuid}"), &[], &auth, Value::Null));
    assert_eq!(r_in.status, 200);
    let jin: Value = serde_json::from_slice(&r_in.body).unwrap();
    assert_eq!((jin["id"].as_str(), jin["task_id"].as_i64(), jin["parent_task_id"].as_i64(), jin["project"].as_str()), (Some(uuid), Some(parent_tid), Some(parent_tid), Some("demo")));
    let logs = jin["log"].as_array().unwrap();
    assert!(logs.iter().any(|r| r["who"] == "owner" && s(&r["text"]).contains("Validate response schemas")));
    assert!(logs.iter().any(|r| r["who"] == "agent" && s(&r["text"]).contains("All schemas match")));

    // Cursor pagination (`?after=<cursor>`)
    let cur = jin["cursor"].as_i64().unwrap().to_string();
    let r_after = api_handle(&hive, req("GET", &format!("/api/subagents/{uuid}"), &[("after", &cur)], &auth, Value::Null));
    assert_eq!(r_after.status, 200);
    assert!(serde_json::from_slice::<Value>(&r_after.body).unwrap()["log"].as_array().unwrap().is_empty());

    // 4. Unknown / JSON-key spoof -> 404; traversal -> 400
    assert_eq!(api_handle(&hive, req("GET", "/api/subagents/status", &[], &auth, Value::Null)).status, 404);
    assert_eq!(api_handle(&hive, req("GET", "/api/subagents/task-999999", &[], &auth, Value::Null)).status, 404);
    assert_eq!(api_handle(&hive, req("GET", "/api/subagents/agent-999999", &[], &auth, Value::Null)).status, 404);
    assert_eq!(api_handle(&hive, req("GET", "/api/subagents/..bad", &[], &auth, Value::Null)).status, 400);

    std::fs::remove_dir_all(state).ok();
}
