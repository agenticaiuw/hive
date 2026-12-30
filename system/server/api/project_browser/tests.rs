use super::proxy::{inject_proxy_html, validate_browser_url};
use super::*;
use crate::api::{handle as api_handle, new_token};
use crate::http::Req;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

fn mk_hive(tag: &str) -> (Arc<Hive>, PathBuf) {
    let state = std::env::temp_dir().join(format!("hive-pb-{tag}-{}-{}", std::process::id(), crate::api::random(4)));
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

#[test]
fn assign_folder_enriches_projects_and_rebinds_agent_tasks() {
    let (hive, state) = mk_hive("assign");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w1','idle',1,1)", &[]);
    let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'','T1','q','open',?,1,1)", args!(aid));
    let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'','T2','q','open',?,1,1)", args!(aid));
    let res = api_handle(&hive, req("POST", &format!("/api/tasks/{t1}/assign-folder"), &[], &auth, json!({"folder": "/Users/you/My Research"})));
    assert_eq!(res.status, 200);
    let j: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((j["ok"].as_bool(), j["slug"].as_str(), j["title"].as_str(), j["path"].as_str()), (Some(true), Some("my-research"), Some("My Research"), Some("/Users/you/My Research")));
    assert_eq!(s(&hive.db.get("select project from tasks where id=?", args!(t2)).unwrap()["project"]), "my-research");
    let projs = ops::list_projects(&hive);
    let p = projs.iter().find(|p| s(&p["slug"]) == "my-research").unwrap();
    assert_eq!((p["has_folder"].as_bool(), p["lead_agent_id"].as_i64(), p["lead_task_id"].as_i64()), (Some(true), Some(aid), Some(t1)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn project_files_and_links_endpoints_sort_filter_and_discover() {
    let (hive, state) = mk_hive("files-links");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let pdir = state.join("work").join("demo");
    std::fs::create_dir_all(pdir.join("sub")).unwrap();
    std::fs::create_dir_all(pdir.join(".git")).unwrap();
    std::fs::write(pdir.join("README.md"), "# Hi").unwrap();
    std::fs::write(pdir.join("main.rs"), "fn main() {}").unwrap();
    std::fs::write(pdir.join(".env"), "SECRET=1").unwrap();
    std::fs::write(pdir.join(".git").join("HEAD"), "ref: refs/heads/main").unwrap();
    std::fs::write(pdir.join("sub").join("notes.md"), "notes").unwrap();

    let rf = api_handle(&hive, req("GET", "/api/projects/demo/files", &[], &auth, Value::Null));
    assert_eq!(rf.status, 200);
    let paths: Vec<String> = serde_json::from_slice::<Value>(&rf.body).unwrap()["files"].as_array().unwrap().iter().map(|f| s(&f["path"])).collect();
    assert_eq!(paths.first().map(String::as_str), Some("README.md"));
    assert!(!paths.iter().any(|p| p.contains(".env") || p.contains(".git")));

    hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,view_html,at,updated) values(0,'demo','Check https://example.com/docs','q','done','See https://rust-lang.org and /app/demo-app.','<div>dashboard</div>',1,1)", &[]);
    let post = api_handle(&hive, req("POST", "/api/projects/demo/links", &[], &auth, json!({"url":"https://example.com/docs","title":"Docs"})));
    assert_eq!(post.status, 200);
    let lid = serde_json::from_slice::<Value>(&post.body).unwrap()["link"]["id"].as_i64().unwrap();
    let jl: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/demo/links", &[], &auth, Value::Null)).body).unwrap();
    assert_eq!(jl["saved"].as_array().unwrap().len(), 1);
    let disc_urls: Vec<String> = jl["discovered"].as_array().unwrap().iter().map(|d| s(&d["url"])).collect();
    let ext_pos = disc_urls.iter().position(|u| u == "https://rust-lang.org").unwrap();
    let app_pos = disc_urls.iter().position(|u| u == "/app/demo-app").unwrap();
    let view_pos = disc_urls.iter().position(|u| u.starts_with("/api/tasks/") && u.ends_with("/view")).unwrap();
    assert!(ext_pos < view_pos && app_pos < view_pos, "real URLs and /app/ routes must precede /api/tasks/:id/view: {disc_urls:?}");
    assert!(!disc_urls.iter().any(|u| u.contains("example.com/docs")));
    assert_eq!(api_handle(&hive, req("DELETE", &format!("/api/projects/demo/links/{lid}"), &[], &auth, Value::Null)).status, 200);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn browser_proxy_blocks_metadata_and_injects_picker() {
    assert_eq!(validate_browser_url("http://169.254.169.254/latest/meta-data").unwrap_err().0, 403);
    assert_eq!(validate_browser_url("http://[fd00:ec2::254]/").unwrap_err().0, 403);
    assert_eq!(validate_browser_url("http://[fe80::1]/").unwrap_err().0, 403);
    assert_eq!(validate_browser_url("ftp://example.com").unwrap_err().0, 400);
    assert!(validate_browser_url("http://127.0.0.1:8790/").is_ok());

    let out = inject_proxy_html("<html><head><title>X</title></head><body><h1>Hi</h1></body></html>", "https://example.com/a");
    assert!(out.contains("<base href=\"https://example.com/a\">") && out.contains("hive-browser-pick") && out.contains("hive-element-picked"));
    assert!(out.contains("data-hive-console=\"1\"") && out.contains("hive-console-error") && out.contains("unhandledrejection"));
    let out_with_base = inject_proxy_html("<html><head><base href=\"https://other.test/\"></head><body></body></html>", "https://example.com/a");
    assert!(out_with_base.contains("hive-console-error") && out_with_base.matches("<base ").count() == 1);
}

#[test]
fn project_changes_handles_non_git_and_git_repos_with_diff_and_traversal_block() {
    let (hive, state) = mk_hive("changes");
    let auth = format!("Bearer {}", new_token(&hive, "test"));

    let ng_dir = state.join("work").join("notes");
    std::fs::create_dir_all(&ng_dir).unwrap();
    std::fs::write(ng_dir.join("doc.md"), "# Notes").unwrap();
    std::fs::write(ng_dir.join(".env"), "SECRET=1").unwrap();
    let ng_res = api_handle(&hive, req("GET", "/api/projects/notes/changes", &[], &auth, Value::Null));
    assert_eq!(ng_res.status, 200);
    let ng_j: Value = serde_json::from_slice(&ng_res.body).unwrap();
    assert_eq!((ng_j["ok"].as_bool(), ng_j["is_git"].as_bool()), (Some(true), Some(false)));
    let ng_files = ng_j["files"].as_array().unwrap();
    assert_eq!(ng_files.len(), 1);
    assert_eq!(s(&ng_files[0]["path"]), "doc.md");
    assert!(ng_files[0]["modified_ms"].as_i64().unwrap_or(0) > 0);

    let git_dir = state.join("work").join("repo");
    std::fs::create_dir_all(&git_dir).unwrap();
    assert!(Command::new("git").current_dir(&git_dir).args(["init", "-b", "main"]).status().unwrap().success());
    let _ = Command::new("git").current_dir(&git_dir).args(["config", "user.email", "test@example.com"]).status();
    let _ = Command::new("git").current_dir(&git_dir).args(["config", "user.name", "Test"]).status();
    std::fs::write(git_dir.join("app.rs"), "fn main() {\n}\n").unwrap();
    assert!(Command::new("git").current_dir(&git_dir).args(["add", "app.rs"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&git_dir).args(["commit", "-m", "init"]).status().unwrap().success());
    std::fs::write(git_dir.join("app.rs"), "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
    std::fs::write(git_dir.join("new.txt"), "hello\nworld\n").unwrap();

    let gr = api_handle(&hive, req("GET", "/api/projects/repo/changes", &[], &auth, Value::Null));
    assert_eq!(gr.status, 200);
    let gj: Value = serde_json::from_slice(&gr.body).unwrap();
    assert_eq!((gj["ok"].as_bool(), gj["is_git"].as_bool(), gj["branch"].as_str()), (Some(true), Some(true), Some("main")));
    let gfiles = gj["files"].as_array().unwrap();
    let app_row = gfiles.iter().find(|f| s(&f["path"]) == "app.rs").unwrap();
    assert_eq!((s(&app_row["status"]).as_str(), app_row["added"].as_u64(), app_row["untracked"].as_bool()), ("modified", Some(1), Some(false)));
    let new_row = gfiles.iter().find(|f| s(&f["path"]) == "new.txt").unwrap();
    assert_eq!((s(&new_row["status"]).as_str(), new_row["untracked"].as_bool()), ("untracked", Some(true)));

    let diff_mod: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/repo/changes", &[("file", "app.rs")], &auth, Value::Null)).body).unwrap();
    assert!(s(&diff_mod["diff"]).contains("+    println!(\"hi\");"));

    let diff_new: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/repo/changes", &[("file", "new.txt")], &auth, Value::Null)).body).unwrap();
    assert!(s(&diff_new["diff"]).contains("+hello\n+world\n"));

    let pf_res = api_handle(&hive, req("GET", "/api/projects/repo/files", &[], &auth, Value::Null));
    assert_eq!(pf_res.status, 200);
    let pf_j: Value = serde_json::from_slice(&pf_res.body).unwrap();
    assert_eq!((pf_j["is_git"].as_bool(), pf_j["branch"].as_str(), pf_j["changed_count"].as_u64()), (Some(true), Some("main"), Some(2)));
    let pf_files = pf_j["files"].as_array().unwrap();
    let pf_app = pf_files.iter().find(|f| s(&f["path"]) == "app.rs").unwrap();
    assert_eq!((s(&pf_app["git_status"]).as_str(), pf_app["added"].as_u64()), ("modified", Some(1)));
    let pf_new = pf_files.iter().find(|f| s(&f["path"]) == "new.txt").unwrap();
    assert_eq!((s(&pf_new["git_status"]).as_str(), pf_new["added"].as_u64(), pf_new["untracked"].as_bool()), ("untracked", Some(2), Some(true)));

    let trav = api_handle(&hive, req("GET", "/api/projects/repo/changes", &[("file", "../notes/doc.md")], &auth, Value::Null));
    assert_eq!(trav.status, 403);

    let links: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/repo/links", &[], &auth, Value::Null)).body).unwrap();
    assert!(links.get("machine_browser_available").is_none());

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn project_files_and_api_files_reconcile_direct_disk_artifacts_and_block_pyramid_paths() {
    let (hive, state) = mk_hive("disk-artifacts");
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let pdir = state.join("work").join("sample-proj");
    std::fs::create_dir_all(pdir.join("var/lib/hive/files")).unwrap();
    std::fs::create_dir_all(pdir.join("src/nested/deep")).unwrap();
    std::fs::write(pdir.join("README.md"), "# SampleProj").unwrap();
    std::fs::write(pdir.join("src/nested/deep/app.ts"), "export const x = 1;").unwrap();
    std::fs::write(pdir.join("var/lib/hive/files/fake-pyramid.mp4"), "nope").unwrap();

    let fdir = state.join("files");
    std::fs::create_dir_all(&fdir).unwrap();
    let old_fid = hive.db.run("insert into files(at,name,node) values(1000,'sample-proj-demo.mp4','vm')", &[]);
    std::fs::write(fdir.join(format!("{old_fid}-sample-proj-demo.mp4")), b"old").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(fdir.join("sample-proj-demo-v3.7.mp4"), b"new-direct-video").unwrap();
    std::fs::write(fdir.join("sub-render.png"), b"png-data").unwrap();
    std::fs::write(fdir.join("other-project.mp4"), b"other").unwrap();

    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,at,updated) values(0,'sample-proj','Demo video','q','done','Old /api/files/1',1000,1000)", &[]);
    let _fu_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,follows_up_id,outcome,at,updated) values(0,'','Subagent render','q','done',?,'Saved /var/lib/hive/files/sub-render.png',2000,2000)", args!(root_t));

    let pf: Value = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/projects/sample-proj/files", &[], &auth, Value::Null)).body).unwrap();
    let repo_paths: Vec<String> = pf["files"].as_array().unwrap().iter().map(|f| s(&f["path"])).collect();
    assert!(repo_paths.contains(&"README.md".to_string()) && repo_paths.contains(&"src/nested/deep/app.ts".to_string()));
    assert!(!repo_paths.iter().any(|p| p.contains("var/lib/hive") || p.starts_with('/')), "pyramid leaked: {repo_paths:?}");

    let arts = pf["artifacts"].as_array().unwrap();
    assert!(arts.iter().any(|a| s(&a["name"]) == "sample-proj-demo-v3.7.mp4" && s(&a["url"]) == "/api/files/sample-proj-demo-v3.7.mp4" && s(&a["source"]) == "disk"));
    assert!(arts.iter().any(|a| s(&a["name"]) == "sub-render.png" && s(&a["url"]) == "/api/files/sub-render.png"));
    assert!(!arts.iter().any(|a| s(&a["name"]) == "other-project.mp4"));
    assert!(arts.iter().all(|a| !s(&a["path"]).contains("/var/lib/hive/")));
    let v37_pos = arts.iter().position(|a| s(&a["name"]) == "sample-proj-demo-v3.7.mp4").unwrap();
    let old_pos = arts.iter().position(|a| s(&a["name"]) == "sample-proj-demo.mp4").unwrap();
    assert!(v37_pos < old_pos, "newest direct disk video must sort ahead of older DB video: {arts:?}");

    let all_files: Vec<Value> = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/files", &[], &auth, Value::Null)).body).unwrap();
    assert!(all_files.iter().any(|f| s(&f["name"]) == "sample-proj-demo-v3.7.mp4" && s(&f["url"]) == "/api/files/sample-proj-demo-v3.7.mp4"));
    let proj_files: Vec<Value> = serde_json::from_slice(&api_handle(&hive, req("GET", "/api/files", &[("project", "sample-proj")], &auth, Value::Null)).body).unwrap();
    assert!(!proj_files.iter().any(|f| s(&f["name"]) == "other-project.mp4"));

    std::fs::remove_dir_all(state).ok();
}
