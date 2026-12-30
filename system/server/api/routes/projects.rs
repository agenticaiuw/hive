//! Authenticated routes for `/api/projects*`, `/api/state`, `/api/search`, and `/api/models`.
use crate::{
    api::{
        auth::{ok_or, part_id, s},
        done_tasks, project_browser, search,
        state::{handle_state, handle_state_popup},
        timeline,
    },
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    ops::{self, Actor},
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let res = match (m, parts) {
        ("GET", ["api", "models"]) => {
            let catalog: serde_json::Map<String, Value> = ["codex", "claude", "antigravity"]
                .into_iter()
                .map(|p| (p.into(), json!(hive.provider_models(p))))
                .collect();
            Res::json(&json!(catalog))
        }
        ("GET", ["api", "state"]) if req.q("view") == "popup" => handle_state_popup(hive, req),
        ("GET", ["api", "state"]) => handle_state(hive, req),
        ("GET", ["api", "search"]) => search::handle_search(hive, req),
        ("GET", ["api", "projects"]) => Res::json(&json!(ops::list_projects(hive))),
        ("POST", ["api", "projects"]) if !s(&b["from_slug"]).trim().is_empty() => {
            ok_or(crate::hive::project_rename::rename_project_body(hive, &s(&b["from_slug"]), b), 400)
        }
        ("POST", ["api", "projects"]) => ok_or(
            ops::upsert_project_full(
                hive,
                Actor::owner(),
                &s(&b["slug"]),
                &s(&b["title"]),
                &s(&b["summary"]),
                b.get("default_nodes"),
                (b["path"].as_str(), b["node"].as_str()),
            ),
            400,
        ),
        ("POST", ["api", "projects", slug, "rename"]) => {
            ok_or(crate::hive::project_rename::rename_project_body(hive, &crate::http::decode(slug), b), 400)
        }
        ("POST", ["api", "projects", slug, "archive"]) => {
            let target = { let bs = s(&b["slug"]); if !bs.trim().is_empty() { bs } else { crate::http::decode(slug) } };
            ok_or(ops::archive_project(hive, &target), 400)
        }
        ("DELETE", ["api", "projects", slug]) => {
            let target = { let bs = s(&b["slug"]); if !bs.trim().is_empty() { bs } else { crate::http::decode(slug) } };
            ok_or(ops::archive_project(hive, &target), 400)
        }
        ("GET", ["api", "projects", slug, "timeline"]) => timeline::handle_project_timeline(hive, &crate::http::decode(slug), req),
        ("GET", ["api", "projects", slug, "done"]) => done_tasks::handle_project_done(hive, &crate::http::decode(slug), req),
        ("POST", ["api", "projects", slug, "terminal"]) => timeline::handle_project_terminal(hive, &crate::http::decode(slug), b),
        ("GET", ["api", "projects", slug, "files"]) => project_browser::handle_project_files(hive, slug),
        ("GET", ["api", "projects", slug, "changes"]) => project_browser::handle_project_changes(hive, slug, req),
        ("GET", ["api", "projects", slug, "commits", sha]) => project_browser::handle_project_commit_diff(hive, &crate::http::decode(slug), sha),
        ("GET", ["api", "commits", sha]) => project_browser::handle_commit_diff(hive, sha, req),
        ("GET", ["api", "projects", slug, "links"]) => project_browser::handle_get_project_links(hive, slug),
        ("POST", ["api", "projects", slug, "links"]) => project_browser::handle_post_project_link(hive, slug, b),
        ("DELETE", ["api", "projects", slug, "links", _]) => project_browser::handle_delete_project_link(hive, slug, part_id(parts, 4)),
        ("POST", ["api", "projects", slug, "sync"]) => ok_or(hive.project_dir(slug).and_then(|dir| {
            let res = hive_protocol::sync::apply(&dir, b)?;
            ops::touch_project(hive, slug, &json!(["vm"]));
            let vm_p = dir.to_string_lossy().into_owned();
            hive.db.run(
                "update projects set path=?, node=case when trim(coalesce(node,''))='' then 'vm' else node end, updated=? where lower(slug)=lower(?) and (trim(coalesce(path,''))='' or lower(coalesce(node,''))='vm')",
                args!(vm_p, now(), slug),
            );
            hive.bump();
            Ok(res)
        }), 400),
        ("GET", ["api", "projects", slug, "sync"]) => ok_or(hive.project_dir(slug).and_then(|dir| {
            let target = if dir.is_dir() {
                dir
            } else {
                hive.db.get("select path from projects where lower(slug)=lower(?)", args!(slug))
                    .map(|r| std::path::PathBuf::from(s(&r["path"])))
                    .filter(|p| p.is_dir())
                    .ok_or_else(|| format!("No synced workspace for project `{slug}` on Hive Server yet."))?
            };
            hive_protocol::sync::pack(&target)
        }), 400),
        _ => return None,
    };
    Some(res)
}
