//! Authenticated routes for server info, pairing, setup, accounts, credentials, phone, vitals, quota, autonomy, settings, and reinstall.
use crate::{
    api::{
        auth::{ok_or, phone_pairing, s, server_public_url},
        provider_quotas,
        state::handle_autonomy,
    },
    hive::Hive,
    http::{Req, Res},
    ops::{self, Actor},
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(in crate::api) fn with_account_defaults(hive: &Hive, mut status: Value) -> Value {
    for account in status["accounts"].as_array_mut().into_iter().flatten() {
        let id = s(&account["id"]);
        let (model, effort) = hive.catalog_default(&id).unwrap_or_default();
        let family = if id == "antigravity" { crate::hive::strip_effort_suffix(&model) } else { &model };
        account["default_model"] = json!(family);
        account["default_effort"] = json!(effort);
    }
    status["efforts"] = json!(hive.all_provider_efforts());
    status["health"] = crate::hive::router::health_map(hive);
    status
}

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let res = match (m, parts) {
        ("GET", ["api", "me"]) => Res::json(&json!({"ok":true,"version":hive.version})),
        ("GET", ["api", "pair", "ticket"]) => ok_or(crate::pairing::pair_ticket(&server_public_url(hive), &hive.state, false), 503),
        ("POST", ["api", "pair", "ticket"]) => ok_or(crate::pairing::pair_ticket(&server_public_url(hive), &hive.state, true), 503),
        ("GET", ["api", "server", "info"]) => Res::json(&json!({"address":server_public_url(hive),"os":std::env::consts::OS,"engine":hive.engine_name(),"version":hive.version})),
        ("POST", ["api", "server", "restore"]) => ok_or(crate::migrate::restore(&hive.state, &req.body).map(|()| json!({"ok":true})), 400),
        ("GET", ["api", "setup", "export"]) => Res::json(&crate::hive::setup::export_setup(hive))
            .header("Content-Disposition", "attachment; filename=\"my-hive.hive-setup.json\""),
        ("POST", ["api", "setup", "import"]) => ok_or(crate::hive::setup::import_setup(hive, b), 400),
        ("GET", ["api", "changelog"]) => {
            let changes = hive.repo.as_deref().map(|r| crate::vm::recent_changes(r, "", 10)).unwrap_or_default();
            Res::json(&json!({"commit": hive.version, "changes": changes}))
        }
        ("GET", ["api", "quota"]) => Res::json(&provider_quotas(hive, req.q("refresh") == "1")),
        ("GET", ["api", "vitals"]) => Res::json(&if req.q("format") == "brief" {
            json!({"brief": hive.vitals_brief_line(), "alerts": hive.vitals_alerts()})
        } else {
            hive.vitals_snapshot(req.q("refresh") == "1")
        }),
        ("GET", ["api", "phone", "bootstrap", dev]) => {
            hive_protocol::phone::seen(&hive.state, dev);
            match hive_protocol::phone::bootstrap::load(&hive.state, dev) {
                Ok(Some(bytes)) => Res::new(200, "application/x-plist", bytes).header("Cache-Control", "no-store"),
                Ok(None) => Res::err(404, "No saved pairing identity."),
                Err(e) => Res::err(400, e),
            }
        }
        ("POST", ["api", "phone", "bootstrap", dev]) => match hive_protocol::phone::bootstrap::save(&hive.state, dev, &req.body) {
            Ok(()) => phone_pairing(hive)
                .map(|(u, t)| Res::json(&json!({"url":u,"token":t,"developerDevice":dev})).header("Cache-Control", "no-store"))
                .unwrap_or_else(|e| e),
            Err(e) => Res::err(409, e),
        },
        ("GET", ["api", "phone"]) => Res::json(&hive_protocol::phone::status(&hive.state)),
        ("POST", ["api", "phone", "passcode"]) => match hive_protocol::phone::save_passcode(&hive.state, &s(&b["passcode"])) {
            Ok(()) => Res::json(&hive_protocol::phone::status(&hive.state)),
            Err(e) => Res::err(409, &e),
        },
        ("GET", ["api", "autonomy"]) => handle_autonomy(hive),
        ("POST", ["api", "autonomy"]) => ok_or(ops::set_autonomy_mode(hive, &s(&b["mode"])), 400),
        ("GET", ["api", "settings", "catalog"]) => Res::json(&crate::hive::settings_catalog::catalog(hive)),
        ("POST", ["api", "settings", "apply"]) => ok_or(crate::hive::settings_catalog::apply_setting(hive, b), 400),
        ("GET", ["api", "settings", "design-pack"]) => Res::json(&crate::hive::design_pack::get_design_pack(hive)),
        ("PUT", ["api", "settings", "design-pack"]) => ok_or(crate::hive::design_pack::save_design_pack(hive, b), 400),
        ("GET", ["api", "dev-mode"]) => {
            let on = hive.db.get("select json_extract(data_json,'$.enabled') as e from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[])
                .is_some_and(|r| r["e"] == 1 || r["e"] == true);
            Res::json(&json!({"enabled": on}))
        }
        ("POST", ["api", "dev-mode"]) => {
            let on = b["enabled"].as_bool().unwrap_or(false);
            let ex = hive.db.get("select id from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[])
                .and_then(|r| r["id"].as_i64());
            let pay = json!({"kind":"hive_config","scope":"developer_mode","status":"open","title":"Developer / Full-Autonomy Mode","data":{"enabled":on}});
            ok_or(match ex { Some(id) => ops::update_object(hive, id, &pay), None => ops::put_object(hive, &pay) }.map(|_| { hive.bump(); json!({"enabled": on}) }), 400)
        }
        ("GET", ["api", "accounts"]) => Res::json(&with_account_defaults(hive, crate::setup::accounts_status(&hive.state))),
        ("POST", ["api", "accounts", action @ ("default" | "login" | "code")]) => {
            let provider = s(&b["provider"]);
            let updated = match *action {
                "default" => crate::setup::set_default_account(&hive.state, &provider),
                "login" => crate::setup::start_account_login(&hive.state, &provider),
                _ => crate::setup::submit_account_code(&hive.state, &provider, &s(&b["code"])),
            };
            ok_or(updated.map(|v| {
                if let Some(id) = crate::setup::normalize_engine(&provider) {
                    hive.invalidate_model_catalog(id);
                }
                with_account_defaults(hive, v)
            }), 400)
        }
        ("GET", ["api", "credentials"]) => ok_or(crate::cred::list_safe().map(|c| json!({"credentials": c})), 500),
        ("POST", ["api", "credentials"]) => ok_or(crate::cred::add_login(&s(&b["site"]), &s(&b["username"]), &s(&b["password"])).map(|c| json!({"ok": true, "credential": c})), 400),
        ("DELETE", ["api", "credentials"]) => {
            let site = if !req.q("site").is_empty() { req.q("site").to_string() } else { s(&b["site"]) };
            let user = if !req.q("username").is_empty() { req.q("username").to_string() } else { s(&b["username"]) };
            ok_or(crate::cred::remove_login(&site, &user).map(|removed| json!({"ok": true, "removed": removed})), 400)
        }
        ("POST", ["api", "reinstall"]) => match ops::reinstall(hive, Actor::owner(), b["pull"].as_bool().unwrap_or(true)) {
            Ok(v) => Res::json(&json!({"ok": true, "text": v.message, "message": v.message, "commit": v.commit, "previous": v.previous, "changes": v.changes})),
            Err(e) => Res::err(500, &e),
        },
        _ => return None,
    };
    Some(res)
}
