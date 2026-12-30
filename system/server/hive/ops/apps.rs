//! Local mini-apps CRUD, PII-sanitized add-on export/import, and workspace add-on publishing.

use super::rules_memory::{add_rule, set_rule_meta};
use crate::db::ops::{clean_ident, sanitize_demo_value, scrub_pii_counted};
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

fn clean_slug(raw: &str) -> Result<String, String> {
    clean_ident(raw, "", "Give a short app slug (1-64 letters, digits, or dashes).")
}

const META: [&str; 10] = ["kind", "category", "tags", "oss_engines", "votes", "author", "repo_url", "tweakable", "preview_url", "how_to_use"];

/// Marketplace metadata of an interface or add-on: what `item` states wins over what is already `known`;
/// anything unstated is an add-on the owner's agent may tweak.
pub(super) fn addon_meta(item: &Value, known: &Value) -> serde_json::Map<String, Value> {
    META.iter().filter_map(|&k| {
        let default = match k { "kind" => Some(json!("addon")), "tweakable" => Some(json!(true)), _ => None };
        Some((k.to_string(), [&item[k], &known[k]].into_iter().find(|v| !v.is_null()).cloned().or(default)?))
    }).collect()
}

/// A stored app as clients and bundles see it: its metadata sits beside its title, like a marketplace entry's.
fn app_row(mut row: Value) -> Value {
    let known = serde_json::from_str(&s(&row["meta"])).unwrap_or(Value::Null);
    if let Some(r) = row.as_object_mut() { r.remove("meta"); r.extend(addon_meta(&Value::Null, &known)); }
    row
}

/// Save a mini-app or interface from `{slug, title, description, html}` plus any marketplace metadata;
/// updating an existing app preserves omitted HTML, title, description, and unstated metadata.
pub fn save_app(hive: &Hive, app: &Value) -> Result<Value, String> {
    let slug = clean_slug(&s(&app["slug"]))?;
    let existing = hive.db.get("select title,description,html,meta from apps where slug=?", args!(slug.clone()));
    let html = match app.get("html") { None | Some(Value::Null) => existing.as_ref().map(|r| s(&r["html"])).unwrap_or_default(), Some(_) => s(&app["html"]) };
    if html.trim().is_empty() || html.len() > 1024 * 1024 { return Err("Give non-empty app HTML under 1 MB.".into()); }
    let title = Some(s(&app["title"])).filter(|t| !t.trim().is_empty())
        .or_else(|| existing.as_ref().map(|r| s(&r["title"])).filter(|t| !t.trim().is_empty())).unwrap_or_else(|| slug.clone());
    let desc = match app.get("description") { Some(Value::String(d)) => d.trim().to_string(), _ => existing.as_ref().map(|r| s(&r["description"])).unwrap_or_default() };
    let known = existing.as_ref().and_then(|r| serde_json::from_str(&s(&r["meta"])).ok()).unwrap_or(Value::Null);
    hive.db.run("insert into apps(slug,title,description,html,meta,updated) values(?,?,?,?,?,?) on conflict(slug) do update set title=excluded.title,description=excluded.description,html=excluded.html,meta=excluded.meta,updated=excluded.updated", args!(slug.clone(), title.trim(), desc, html, Value::Object(addon_meta(app, &known)).to_string(), now()));
    hive.bump();
    Ok(hive.db.get("select slug,title,description,version,updated,meta from apps where slug=?", args!(slug)).map(app_row).unwrap_or(json!({})))
}

/// Update only title, description, and marketplace metadata of an existing local app without touching its HTML or state.
pub fn update_app_meta(hive: &Hive, slug_raw: &str, patch: &Value) -> Result<Value, String> {
    let slug = clean_slug(slug_raw)?;
    let existing = hive.db.get("select title,description,meta from apps where slug=?", args!(slug.clone())).ok_or_else(|| format!("no app '{slug}'"))?;
    let title = Some(s(&patch["title"])).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s(&existing["title"]));
    let desc = match patch.get("description") { Some(Value::String(d)) => d.trim().to_string(), _ => s(&existing["description"]) };
    let known = serde_json::from_str(&s(&existing["meta"])).unwrap_or(Value::Null);
    hive.db.run("update apps set title=?, description=?, meta=?, updated=? where slug=?", args!(title.trim(), desc, Value::Object(addon_meta(patch, &known)).to_string(), now(), slug.clone()));
    hive.bump();
    Ok(hive.db.get("select slug,title,description,version,updated,meta from apps where slug=?", args!(slug)).map(app_row).unwrap_or(json!({})))
}

pub fn list_apps(hive: &Hive) -> Vec<Value> {
    hive.db.all("select slug,title,description,version,updated,meta from apps where coalesce(case when json_valid(meta) then json_extract(meta,'$.kind') else '' end,'')!='system' and slug not in ('parakeet-voice','kokoro-tts') order by updated desc limit 100", &[]).into_iter().map(app_row).collect()
}

pub fn update_app_state(hive: &Hive, slug: &str, patch: &Value) -> Result<Value, String> {
    let slug = clean_slug(slug)?;
    let row = if patch.is_null() {
        hive.db.get("select state_json, version from apps where slug=?", args!(slug.clone()))
    } else {
        hive.db.get("update apps set state_json=json_patch(state_json, ?), version=version+1, updated=? where slug=? returning state_json, version", args!(patch.to_string(), now(), slug.clone()))
    };
    let row = row.ok_or(format!("no app '{slug}'"))?;
    hive.bump();
    Ok(json!({"version": row["version"], "state": serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}))}))
}

pub fn export_addon(hive: &Hive, slug: &str) -> Result<Value, String> {
    let slug = clean_slug(slug)?;
    let mut app = hive.db.get("select slug,title,description,html,state_json,meta from apps where slug=?", args!(slug.clone())).map(app_row).ok_or(format!("no app '{slug}'"))?;
    let (html, mut redacted) = scrub_pii_counted(&s(&app["html"]));
    let (title, nt) = scrub_pii_counted(&s(&app["title"]));
    let (desc, nd) = scrub_pii_counted(&s(&app["description"]));
    redacted += nt + nd;
    let raw_st = serde_json::from_str::<Value>(&s(&app["state_json"])).unwrap_or(json!({}));
    let demo_state = sanitize_demo_value("", &raw_st, &mut redacted);
    let Some(m) = app.as_object_mut() else { return Ok(json!({"format": "hive-addon-v1"})); };
    m.remove("state_json");
    m.insert("html".into(), json!(html.clone()));
    m.insert("title".into(), json!(title));
    m.insert("description".into(), json!(desc));
    let rules = hive.db.all("select text,scope,code,coalesce(check_cmd,'') as check_cmd from rules where active=1 and lower(scope)=lower(?)", args!(format!("project:{slug}")));
    Ok(json!({"format": "hive-addon-v1", "permissions": [], "sha256": crate::util::hash(&html), "redacted_count": redacted, "demo_state": demo_state, "app": app, "rules": rules}))
}

pub fn publish_sanitized_workspace(hive: &Hive, task_id: i64, title: &str, description: &str) -> Result<Value, String> {
    let row = hive.db.get("select title, view_html, view_state from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let raw_html = s(&row["view_html"]);
    if raw_html.trim().is_empty() { return Err(format!("Task #{task_id} has no HTML workspace to publish.")); }
    let (sanitized_html, mut redacted) = scrub_pii_counted(&raw_html);
    let raw_title = if !title.trim().is_empty() { title.trim().to_string() } else { let t = s(&row["title"]); if t.trim().is_empty() { format!("Workspace {task_id}") } else { t } };
    let raw_desc = if !description.trim().is_empty() { description.trim().to_string() } else { "Reusable interactive Hive interface (PII-stripped).".into() };
    let (clean_title, nt) = scrub_pii_counted(&raw_title);
    let (clean_desc, nd) = scrub_pii_counted(&raw_desc);
    redacted += nt + nd;
    let raw_state = serde_json::from_str::<Value>(&s(&row["view_state"])).unwrap_or(json!({}));
    let demo_state = sanitize_demo_value("", &raw_state, &mut redacted);
    let slug_src: String = clean_title.split_whitespace().filter(|w| !w.starts_with("[redacted-")).collect::<Vec<_>>().join(" ");
    let slug = clean_slug(&slug_src).unwrap_or_else(|_| format!("workspace-{task_id}"));
    save_app(hive, &json!({"slug": slug, "title": clean_title, "description": clean_desc, "kind": "interface", "tweakable": true, "html": sanitized_html}))?;
    hive.db.run("update apps set state_json=? where slug=?", args!(demo_state.to_string(), slug.clone()));
    let mut bundle = export_addon(hive, &slug)?;
    bundle["redacted_count"] = json!(redacted);
    bundle["demo_state"] = demo_state.clone();
    let dir = if cfg!(test) { hive.state.join("addons").join(&slug) } else { std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/hive/addons").join(&slug)).unwrap_or_else(|| hive.state.join("addons").join(&slug)) };
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join("index.html"), &sanitized_html);
        let _ = std::fs::write(dir.join("addon.json"), serde_json::to_string_pretty(&bundle).unwrap_or_else(|_| bundle.to_string()));
    }
    Ok(json!({"ok": true, "slug": slug, "title": clean_title, "description": clean_desc, "sanitized_html": sanitized_html, "demo_state": demo_state, "redacted_count": redacted, "bundle": bundle, "path": dir.to_string_lossy()}))
}

pub fn import_addon(hive: &Hive, bundle: &Value) -> Result<Value, String> {
    let app = &bundle["app"];
    let html = s(&app["html"]);
    let want_hash = s(&bundle["sha256"]);
    if !want_hash.is_empty() && crate::util::hash(&html) != want_hash.trim().to_ascii_lowercase() {
        return Err("Add-on SHA-256 integrity check failed; refused to install.".into());
    }
    let saved = save_app(hive, app)?;
    let mut added_rules = 0;
    for r in bundle["rules"].as_array().into_iter().flatten() {
        let text = s(&r["text"]);
        if !text.trim().is_empty() {
            if let Ok(rid) = add_rule(hive, &text, "Imported Hive add-on", &s(&r["scope"])) {
                set_rule_meta(hive, rid, &s(&r["check_cmd"]), &r["when"]);
                added_rules += 1;
            }
        }
    }
    Ok(json!({"app": saved, "rules_added": added_rules, "permissions": bundle["permissions"]}))
}
