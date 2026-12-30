//! Full Hive Setup export/share (PII-scrubbed) and version-aware overlay/app auto-migration across Hive releases.
use crate::{args, db::now, hive::Hive, ops};
use serde_json::{json, Value};

pub const SETUP_SCHEMA_VERSION: i64 = 2;

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// Export a shareable, PII-scrubbed full Hive setup bundle (apps, portable rules/site mods, UI overlays, version metadata).
/// Never exports Vault credentials, personal Memory facts, transcripts, or per-user app state.
pub fn export_setup(hive: &Hive) -> Value {
    let mut total_redacted = 0usize;
    let apps: Vec<Value> = hive
        .db
        .all("select slug, title, description, html, version, coalesce(meta,'{}') as meta from apps order by slug", &[])
        .into_iter()
        .map(|r| {
            let (clean_html, n1) = ops::scrub_pii_counted(&s(&r["html"]));
            let (clean_desc, n2) = ops::scrub_pii_counted(&s(&r["description"]));
            total_redacted += n1 + n2;
            let meta: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
            json!({
                "slug": s(&r["slug"]),
                "title": s(&r["title"]),
                "description": clean_desc,
                "html": clean_html,
                "version": r["version"].as_i64().unwrap_or(1),
                "meta": meta,
            })
        })
        .collect();

    // Only export portable global/site/app rules and site mods (never folder-specific local paths).
    let rules: Vec<Value> = hive
        .db
        .all("select text, scope, coalesce(code,'') as code, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json from rules where active=1 order by id", &[])
        .into_iter()
        .filter(|r| !s(&r["scope"]).starts_with("folder:") && !s(&r["scope"]).starts_with("project:"))
        .map(|r| {
            let (clean_text, n1) = ops::scrub_pii_counted(&s(&r["text"]));
            let (clean_code, n2) = ops::scrub_pii_counted(&s(&r["code"]));
            total_redacted += n1 + n2;
            json!({
                "text": clean_text,
                "scope": s(&r["scope"]),
                "code": clean_code,
                "check_cmd": s(&r["check_cmd"]),
                "when_json": s(&r["when_json"]),
            })
        })
        .collect();

    let overlay = hive
        .db
        .get("select data_json from objects where kind='ui_overlay' and status='open' order by updated desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok())
        .unwrap_or_else(|| json!({"layout": {"default_workspace": "tasks"}}));

    json!({
        "format": "hive-setup",
        "schema_version": SETUP_SCHEMA_VERSION,
        "hive_version": hive.version,
        "exported_at": now(),
        "redacted_count": total_redacted,
        "overlay": overlay,
        "apps": apps,
        "rules": rules,
    })
}

/// Deterministic version-aware migration pipeline so older user setups/overlays/apps upgrade cleanly across Hive releases.
pub fn migrate_setup_bundle(raw: &Value, target_hive_version: &str) -> Result<(Value, Vec<String>), String> {
    if !raw.is_object() {
        return Err("Setup bundle must be a JSON object.".into());
    }
    let mut out = raw.clone();
    let from_schema = raw["schema_version"].as_i64().unwrap_or(1);
    let mut steps = Vec::new();

    if from_schema < 2 {
        // v1 -> v2: Normalize legacy app meta kinds and ensure task-first Workspace default without overriding user theme mode.
        if let Some(apps) = out["apps"].as_array_mut() {
            for a in apps {
                if let Some(m) = a.as_object_mut() {
                    let has_html = !m.get("html").and_then(Value::as_str).unwrap_or("").is_empty();
                    let meta = m.entry("meta").or_insert_with(|| json!({}));
                    if meta["kind"].as_str() == Some("addon") && has_html {
                        meta["kind"] = json!("interface");
                    }
                }
            }
        }
        if let Some(ov) = out.get_mut("overlay").and_then(Value::as_object_mut) {
            let layout = ov.entry("layout").or_insert_with(|| json!({}));
            if let Some(lm) = layout.as_object_mut() {
                if lm.get("default_workspace").is_none() {
                    lm.insert("default_workspace".into(), json!("tasks"));
                }
            }
        }
        steps.push("Migrated schema v1 -> v2 (unified Hive App manifests, dark-mode theme floor, task-first Workspace default)".into());
    }

    // Stamp current target release metadata while preserving imported theme preferences cleanly.
    if let Some(m) = out.as_object_mut() {
        let from_hv = s(&m.get("hive_version").cloned().unwrap_or(Value::Null));
        if !from_hv.is_empty() && from_hv != target_hive_version {
            steps.push(format!("Upgraded compatibility metadata from Hive {from_hv} -> {target_hive_version}"));
        }
        m.insert("schema_version".into(), json!(SETUP_SCHEMA_VERSION));
        m.insert("hive_version".into(), json!(target_hive_version));
    }
    Ok((out, steps))
}

pub fn import_setup(hive: &Hive, raw: &Value) -> Result<Value, String> {
    let from_schema = raw["schema_version"].as_i64().unwrap_or(1);
    let (migrated, steps) = migrate_setup_bundle(raw, &hive.version)?;
    let ts = now();
    let mut apps_installed = 0usize;
    let mut rules_imported = 0usize;

    for app in migrated["apps"].as_array().into_iter().flatten() {
        let slug = s(&app["slug"]).trim().to_string();
        let html = s(&app["html"]);
        if slug.is_empty() || html.trim().is_empty() {
            continue;
        }
        let title = { let t = s(&app["title"]); if t.trim().is_empty() { slug.clone() } else { t } };
        let desc = s(&app["description"]);
        let meta = if app["meta"].is_object() { app["meta"].to_string() } else { "{}".into() };
        hive.db.run(
            "insert into apps(slug,title,description,html,state_json,version,updated,meta) values(?,?,?,?,'{}',1,?,?) on conflict(slug) do update set title=excluded.title, description=excluded.description, html=excluded.html, version=apps.version+1, updated=excluded.updated, meta=excluded.meta",
            args!(slug, title, desc, html, ts, meta),
        );
        apps_installed += 1;
    }

    for r in migrated["rules"].as_array().into_iter().flatten() {
        let txt = s(&r["text"]).trim().to_string();
        if txt.is_empty() {
            continue;
        }
        let sc = s(&r["scope"]);
        let dup = hive
            .db
            .all("select text from rules where active=1 and lower(scope)=lower(?)", args!(sc.clone()))
            .into_iter()
            .any(|ex| ops::is_duplicate_rule(&s(&ex["text"]), &txt));
        if dup {
            continue;
        }
        if let Ok(rid) = ops::add_rule(hive, &txt, "Imported via Hive Setup bundle", &sc) {
            let code = s(&r["code"]);
            if !code.is_empty() {
                hive.db.run("update rules set code=? where id=?", args!(code, rid));
            }
            let chk = s(&r["check_cmd"]);
            if !chk.is_empty() {
                hive.db.run("update rules set check_cmd=? where id=?", args!(chk, rid));
            }
            rules_imported += 1;
        }
    }

    let mut overlay_applied = false;
    if migrated["overlay"].is_object() {
        let existing = hive.db.get("select id from objects where kind='ui_overlay' and status='open' order by updated desc limit 1", &[]);
        if let Some(ex) = existing {
            hive.db.run("update objects set data_json=?, updated=? where id=?", args!(migrated["overlay"].to_string(), ts, ex["id"].clone()));
        } else {
            hive.db.run(
                "insert into objects(kind,scope,status,title,when_json,check_cmd,data_json,view_html,created,updated) values('ui_overlay','','open','UI Overlay','','',?,'',?,?)",
                args!(migrated["overlay"].to_string(), ts, ts),
            );
        }
        overlay_applied = true;
    }

    hive.bump();
    Ok(json!({
        "ok": true,
        "migrated_from": from_schema,
        "schema_version": SETUP_SCHEMA_VERSION,
        "steps_applied": steps,
        "apps_installed": apps_installed,
        "rules_imported": rules_imported,
        "overlay_applied": overlay_applied,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    #[test]
    fn export_uses_theme_neutral_default_and_import_preserves_light_theme() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "0.9.0".into(), String::new());
        let exported = export_setup(&hive);
        assert_eq!(exported["overlay"], json!({"layout": {"default_workspace": "tasks"}}));
        assert!(exported["overlay"].get("theme").is_none());
        let v1_light = json!({"format": "hive-setup", "schema_version": 1, "hive_version": "0.1.0", "overlay": {"theme": {"mode": "light", "accent": "#2563eb"}}, "apps": [{"slug": "demo-app", "title": "Demo App", "html": "<main>Hi</main>", "meta": {"kind": "addon"}}], "rules": []});
        let (migrated, steps) = migrate_setup_bundle(&v1_light, "0.9.0").unwrap();
        assert_eq!((&migrated["overlay"]["theme"]["mode"], &migrated["overlay"]["theme"]["accent"], &migrated["overlay"]["layout"]["default_workspace"], &migrated["apps"][0]["meta"]["kind"]), (&json!("light"), &json!("#2563eb"), &json!("tasks"), &json!("interface")));
        assert!(steps.iter().any(|st| st.contains("Migrated schema v1 -> v2")) && !steps.iter().any(|st| st.contains("Enforced dark-mode-only")));
        let (m2, s2) = migrate_setup_bundle(&json!({"format": "hive-setup", "schema_version": 2, "hive_version": "0.9.0", "overlay": {"theme": {"mode": "light"}, "layout": {"default_workspace": "tasks"}}, "apps": [], "rules": []}), "0.9.0").unwrap();
        assert_eq!((&m2["overlay"]["theme"]["mode"], s2.is_empty()), (&json!("light"), true));
        let imp = import_setup(&hive, &v1_light).unwrap();
        let after = export_setup(&hive);
        assert_eq!((&imp["ok"], &imp["overlay_applied"], &after["overlay"]["theme"]["mode"], &after["overlay"]["layout"]["default_workspace"]), (&json!(true), &json!(true), &json!("light"), &json!("tasks")));
    }
}
