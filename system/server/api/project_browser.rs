//! Project workspace folder assignment, project file browser, project git/recent changes,
//! saved/discovered project links, and embedded HTML proxy with Cursor-style element picker.

use crate::{args, hive::Hive, http::Res, ops::{self, Actor}};
use serde_json::{json, Value};

mod commit_diff;
mod files;
mod git_changes;
mod links;
mod proxy;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_deeplinks;

pub(super) use commit_diff::{handle_commit_diff, handle_project_commit_diff};
pub(super) use files::{handle_project_files, list_files_with_disk};
pub(super) use git_changes::{handle_project_changes, working_tree_diff_for_file};
pub(super) use links::{handle_delete_project_link, handle_get_project_links, handle_post_project_link};
pub(super) use proxy::handle_browser_proxy;

pub(super) fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}

fn clean_slug_from(raw: &str, fallback: &str) -> String {
    let cleaned = raw.trim().to_ascii_lowercase().chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    hive_protocol::short(if cleaned.is_empty() { fallback } else { &cleaned }, 64)
}

fn folder_basename(folder: &str) -> String {
    folder.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()
        .map(str::trim).filter(|x| !x.is_empty()).unwrap_or("project").to_string()
}

/// `POST /api/tasks/:id/assign-folder`
pub(super) fn handle_assign_folder(hive: &Hive, tid: i64, b: &Value) -> Res {
    let raw_folder = s(&b["folder"]).trim().to_string();
    let folder = {
        let t = raw_folder.trim_end_matches(['/', '\\']);
        if t.is_empty() && raw_folder == "/" { "/".into() } else { t.to_string() }
    };
    if folder.is_empty() { return Res::err(400, "Folder path is required."); }
    let Some(task) = hive.db.get("select id, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(tid)) else {
        return Res::err(404, "No such task.");
    };
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let base = folder_basename(&folder);
    let raw_slug = s(&b["slug"]);
    let slug = clean_slug_from(if raw_slug.trim().is_empty() { &base } else { raw_slug.trim() }, &format!("project-{tid}"));
    let title = base;

    if let Err(e) = ops::upsert_project_full(hive, Actor::owner(), &slug, &title, "", None, (Some(&folder), None)) {
        return Res::err(400, &e);
    }
    if aid > 0 {
        hive.db.run("update projects set lead_agent_id=? where lower(slug)=lower(?) and coalesce(lead_agent_id,0)=0", args!(aid, slug.clone()));
    }
    hive.db.run("update projects set lead_task_id=? where lower(slug)=lower(?) and coalesce(lead_task_id,0)=0", args!(tid, slug.clone()));
    if aid > 0 {
        hive.db.run("update tasks set project=? where id=? or agent_id=?", args!(slug.clone(), tid, aid));
    } else {
        hive.db.run("update tasks set project=? where id=?", args!(slug.clone(), tid));
    }
    hive.bump();
    Res::json(&json!({ "ok": true, "slug": slug, "title": title, "path": folder }))
}
