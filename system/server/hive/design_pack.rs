//! Open-source read/write Design Style Pack discovery, persistence, and UI/design rule extraction.
use crate::{db::rules_ops, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const DEFAULT_NAME: &str = "default-design-style-pack";
const DEFAULT_DESC: &str = "Default open-source design style pack for Hive UI craft verification.";
const DESIGN_KEYWORDS: &[&str] = &[
    "design", "border", "subtitle", "clutter", "middle dot", "middle-dot",
    "typography", "palette", "contrast", "spacing", "layout",
];
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn default_pack() -> Value {
    json!({
        "schema_version": "1.0.0",
        "name": DEFAULT_NAME,
        "description": DEFAULT_DESC,
        "palette": {
            "dark_mode_default": true, "enforce_dark_canvas": false, "ban_light_mode_media": false,
            "max_bg_luminance": 0.055, "obsidian_surfaces": ["#0a0c10", "#0e0f12", "#12161e", "#161b24"],
            "primary_accent": "#5B9BF8",
            "ban_yellow_accents": {"enabled": false, "h_min": 36, "h_max": 68, "s_min": 0.35, "l_min": 0.25, "l_max": 0.82}
        },
        "typography": {
            "primary_font": "Inter", "max_font_sizes": 5, "target_font_sizes": 4,
            "ban_uppercase_eyebrows": false, "ban_mono_nav_controls": false,
            "require_tabular_nums_on_numeric": true, "text_wrap_balance_on_subtitles": true
        },
        "borders_and_layout": {
            "max_nested_border_depth": 1, "max_card_bordered_boxes": 5,
            "ban_left_accent_bars": true, "concentric_corner_radii": true, "ban_nested_modals": true
        },
        "controls_and_interaction": {
            "ban_native_select": false, "ban_native_macos_dropdowns": false, "ban_swiftui_sheet_modals": false,
            "ban_scroll_fade_traps": true, "max_primary_buttons_per_view": 1, "max_stacked_toasts": 1,
            "pointing_hand_cursor": true, "ban_lightbox_chrome": false, "ban_row_inline_delete_x": false,
            "require_mobile_composer_enterkeyhint": true, "require_overlay_scrim_and_consume": true
        },
        "ornamentation_and_copy": {
            "ban_middle_dot_separators": false, "ban_pipe_separators": false, "ban_sparkle_and_wand_icons": true,
            "ban_emoji_ui_icons": false, "ban_decorative_gradients": true, "ban_grid_backgrounds": true,
            "ban_pulsing_dots": true, "ban_button_arrows": false, "ban_raw_utc_timestamps": true,
            "ban_duplicate_adjacent_headings_metrics": true, "ban_bare_confirm_buttons": true,
            "ban_performative_privacy_copy": true, "ban_raw_json_or_epoch_dumps": true, "ban_ai_buzzwords": true
        },
        "density": {
            "max_card_words": 90, "max_static_card_words": 110, "max_section_words": 140,
            "max_card_elements": 18, "max_viewport_controls": 45, "max_row_lines": 3,
            "routine_badge_ratio_threshold": 0.5
        },
        "project_overrides": {}
    })
}

fn candidate_dirs(hive: &Hive) -> Vec<PathBuf> {
    let mut dirs = vec![hive.state.join("rules").join("design")];
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|h| !h.is_empty()) {
        let hdir = PathBuf::from(home).join(".hive").join("rules").join("design");
        if !dirs.iter().any(|d| d == &hdir) { dirs.push(hdir); }
    }
    dirs
}

fn is_style_pack_filename(name: &str) -> bool {
    name == "style-pack.json" || (name.ends_with("-style-pack.json") && name.len() > "-style-pack.json".len())
}

fn discover_pack(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| is_style_pack_filename(n))
            .collect();
        names.sort();
        if let Some(first) = names.into_iter().next() { return Some(dir.join(first)); }
    }
    None
}

fn is_design_rule(row: &Value) -> bool {
    if let Ok(w) = serde_json::from_str::<Value>(&s(&row["when_json"])) {
        if w["category"].as_str().is_some_and(|c| c.trim().eq_ignore_ascii_case("ui")) { return true; }
        if w["categories"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str().is_some_and(|c| c.trim().eq_ignore_ascii_case("ui")))) { return true; }
    }
    let low = s(&row["text"]).to_ascii_lowercase();
    DESIGN_KEYWORDS.iter().any(|kw| low.contains(kw))
}

pub fn active_design_rules(hive: &Hive) -> Vec<Value> {
    hive.db
        .all("select * from rules where active=1 and coalesce(archived_at,0)=0 and coalesce(code,'')='' order by id desc", &[])
        .into_iter().filter(is_design_rule).map(rules_ops::hydrate_rule).collect()
}

fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}.{}", std::process::id(), TMP_SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, content).map_err(|e| format!("Failed writing {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed moving {} into place: {e}", path.display()));
    }
    Ok(())
}

fn get_design_pack_in(hive: &Hive, dirs: &[PathBuf]) -> Value {
    let loaded = discover_pack(dirs).and_then(|p| {
        let raw = std::fs::read_to_string(&p).ok()?;
        let val = serde_json::from_str::<Value>(&raw).ok().filter(Value::is_object)?;
        Some((p, val))
    });
    let (found, path, pack) = match loaded {
        Some((p, val)) => (true, p.to_string_lossy().into_owned(), val),
        None => (false, String::new(), default_pack()),
    };
    let name = {
        let n = s(&pack["name"]).trim().to_string();
        if !n.is_empty() { n } else if found { Path::new(&path).file_stem().and_then(|x| x.to_str()).unwrap_or(DEFAULT_NAME).into() } else { DEFAULT_NAME.into() }
    };
    let description = { let d = s(&pack["description"]).trim().to_string(); if !d.is_empty() { d } else { DEFAULT_DESC.into() } };
    json!({
        "found": found, "path": path, "name": name, "description": description,
        "anti_slop_enabled": crate::hive::settings_catalog::anti_slop_ui_verification_enabled(hive),
        "pack": pack, "design_rules": active_design_rules(hive),
    })
}

fn save_design_pack_in(hive: &Hive, dirs: &[PathBuf], body: &Value) -> Result<Value, String> {
    if body.get("pack").is_some_and(|v| !v.is_null() && !v.is_object()) { return Err("`pack` must be a JSON object.".into()); }
    if body.get("anti_slop_enabled").is_some_and(|v| !v.is_null() && !v.is_boolean()) { return Err("`anti_slop_enabled` must be a boolean.".into()); }
    let (anti_slop, pack) = (body.get("anti_slop_enabled").and_then(Value::as_bool), body.get("pack").filter(|v| v.is_object()));
    if anti_slop.is_none() && pack.is_none() { return Err("Provide `pack` object and/or `anti_slop_enabled` boolean.".into()); }
    if let Some(v) = anti_slop {
        crate::hive::settings_catalog::apply_setting(hive, &json!({"key": "anti_slop_ui_verification", "value": v}))?;
    }
    if let Some(pack_obj) = pack {
        let primary = dirs.first().cloned().unwrap_or_else(|| hive.state.join("rules").join("design"));
        let target = discover_pack(dirs).unwrap_or_else(|| primary.join("style-pack.json"));
        let mut pretty = serde_json::to_string_pretty(pack_obj).map_err(|e| e.to_string())?;
        pretty.push('\n');
        write_atomic(&target, &pretty)?;
        let target_canon = std::fs::canonicalize(&target).ok();
        if let Some(fname) = target.file_name() {
            for dir in dirs {
                let peer = dir.join(fname);
                if peer == target || !peer.is_file() { continue; }
                if target_canon.is_some() && std::fs::canonicalize(&peer).ok() == target_canon { continue; }
                write_atomic(&peer, &pretty)?;
            }
        }
        hive.bump();
    }
    let mut out = get_design_pack_in(hive, dirs);
    out["ok"] = json!(true);
    Ok(out)
}

pub fn get_design_pack(hive: &Hive) -> Value { get_design_pack_in(hive, &candidate_dirs(hive)) }

pub fn save_design_pack(hive: &Hive, body: &Value) -> Result<Value, String> { save_design_pack_in(hive, &candidate_dirs(hive), body) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{args, db::{now, Db}, hive::Engine};

    #[test]
    fn default_fallback_discovery_atomic_put_sync_and_design_rules() {
        let root = std::env::temp_dir().join(format!("hive-dp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (st, sec) = (root.join("state"), root.join("home_design"));
        let dirs = vec![st.join("rules").join("design"), sec.clone()];
        let hive = Hive::new(Db::open(":memory:"), st.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into());
        let miss = get_design_pack_in(&hive, &dirs);
        assert_eq!((miss["found"].as_bool(), miss["path"].as_str(), miss["anti_slop_enabled"].as_bool()), (Some(false), Some(""), Some(true)));
        for k in ["palette", "typography", "borders_and_layout", "controls_and_interaction", "ornamentation_and_copy", "density", "project_overrides"] {
            assert!(miss["pack"][k].is_object(), "missing default section {k}");
        }
        let created = save_design_pack_in(&hive, &dirs, &json!({"pack":{"name":"created-pack","palette":{"primary_accent":"#102030"}}})).unwrap();
        let default_path = st.join("rules").join("design").join("style-pack.json");
        assert_eq!((created["ok"].as_bool(), created["found"].as_bool(), created["path"].as_str()), (Some(true), Some(true), Some(default_path.to_string_lossy().as_ref())));
        std::fs::remove_file(&default_path).unwrap();
        std::fs::create_dir_all(&sec).unwrap();
        let sec_file = sec.join("studio-style-pack.json");
        std::fs::write(&sec_file, r##"{"name":"studio-pack","description":"Studio UI profile","palette":{"primary_accent":"#3366FF"}}"##).unwrap();
        std::fs::write(sec.join("z-style-pack.json"), r##"{"name":"z-pack"}"##).unwrap();
        let disc = get_design_pack_in(&hive, &dirs);
        assert_eq!((disc["found"].as_bool(), disc["name"].as_str(), disc["path"].as_str()), (Some(true), Some("studio-pack"), Some(sec_file.to_string_lossy().as_ref())));
        let pri_file = st.join("rules").join("design").join("studio-style-pack.json");
        std::fs::write(&pri_file, r##"{"name":"primary-pack","palette":{"primary_accent":"#112233"}}"##).unwrap();
        let saved = save_design_pack_in(&hive, &dirs, &json!({"anti_slop_enabled":false,"pack":{"name":"updated-pack","description":"Updated","palette":{"primary_accent":"#44AA99"}}})).unwrap();
        assert_eq!((saved["ok"].as_bool(), saved["found"].as_bool(), saved["name"].as_str(), saved["anti_slop_enabled"].as_bool()), (Some(true), Some(true), Some("updated-pack"), Some(false)));
        let pri_v: Value = serde_json::from_str(&std::fs::read_to_string(&pri_file).unwrap()).unwrap();
        let sec_v: Value = serde_json::from_str(&std::fs::read_to_string(&sec_file).unwrap()).unwrap();
        assert_eq!((pri_v["palette"]["primary_accent"].as_str(), sec_v["palette"]["primary_accent"].as_str()), (Some("#44AA99"), Some("#44AA99")));
        hive.db.run("insert into rules(text,quote,scope,when_json,at,active,status) values('Avoid nested borders on cards','q','','',1,1,'active'),('Keep subtle typography and contrast','q','','',2,1,'active'),('Enforce visual craft','q','','{\"category\":\"ui\"}',3,1,'active'),('Retry network calls with backoff','q','','',4,1,'active'),('Archived layout rule','q','','',5,0,'archived')", &[]);
        let rules = active_design_rules(&hive);
        assert_eq!(rules.len(), 3);
        assert!(rules.iter().all(|r| !s(&r["text"]).contains("network") && !s(&r["text"]).contains("Archived")));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash("tok"), "t", now()));
        let call = |m: &str, body: Option<Value>| crate::api::handle(&hive, crate::http::Req { method: m.into(), path: "/api/settings/design-pack".into(), query: Default::default(), headers: [("authorization".into(), "Bearer tok".into()), ("host".into(), "127.0.0.1:8790".into())].into(), body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(), peer: "127.0.0.1:1".into() });
        let g = call("GET", None);
        let gv: Value = serde_json::from_slice(&g.body).unwrap();
        assert_eq!((g.status, gv["found"].as_bool(), gv["name"].as_str(), gv["design_rules"].as_array().map(Vec::len)), (200, Some(true), Some("updated-pack"), Some(3)));
        let p = call("PUT", Some(json!({"anti_slop_enabled":true,"pack":{"name":"http-saved","palette":{"primary_accent":"#2255EE"}}})));
        let pv: Value = serde_json::from_slice(&p.body).unwrap();
        assert_eq!((p.status, pv["ok"].as_bool(), pv["name"].as_str(), pv["anti_slop_enabled"].as_bool()), (200, Some(true), Some("http-saved"), Some(true)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
