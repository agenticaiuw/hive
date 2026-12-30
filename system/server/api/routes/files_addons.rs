//! Authenticated routes for `/api/files*`, `/api/file-preview*`, `/api/browser/proxy`, `/api/addons/*`, `/api/apps*`, `/app/:slug`, `/api/voice/*`, `/api/tts/*`, `/api/drafts`, and `/api/ui/kit-guide`.
use crate::{
    api::{
        auth::{file_res, id_q, ok_or, s, with_kit},
        file_preview, project_browser,
    },
    args,
    hive::Hive,
    http::{Req, Res},
    ops,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let res = match (m, parts) {
        ("GET", ["api", "ui", "kit-guide"]) => Res::json(&json!({"guide": ops::KIT_GUIDE})),
        ("GET", ["api", "addons", "marketplace"]) => Res::json(&ops::search_addons(hive, req.q("q"))),
        ("POST", ["api", "addons", "publish"]) => {
            let slug = s(&b["slug"]);
            if b["gated"] == true {
                let mut ui_args = json!({"action": "publish_addon", "slug": slug});
                let aid = s(&b["approval_id"]);
                if !aid.trim().is_empty() { ui_args["approval_id"] = json!(aid.trim()); }
                ok_or(hive.run_gated_ui_action(&ui_args, &s(&b["session"]), b["task"].as_i64().unwrap_or(0)), 400)
            } else {
                ok_or(ops::publish_addon(hive, &slug).inspect(|_| {
                    let _ = ops::resolve_matching_approvals(hive, "publish_addon", &format!("Owner published add-on {slug} to Marketplace"), &slug);
                }), 400)
            }
        }
        ("POST", ["api", "addons", "install"]) => {
            let slug = s(&b["slug"]);
            ok_or(ops::install_addon(hive, &slug).inspect(|_| {
                let _ = ops::resolve_matching_approvals(hive, "install_addon", &format!("Owner installed add-on {slug}"), &slug);
            }), 400)
        }
        ("GET", ["api", "voice", "status"]) => Res::json(&ops::voice_status(hive)),
        ("POST", ["api", "voice", "settings"]) => ok_or(ops::save_voice_settings(hive, b), 400),
        ("POST", ["api", "voice", "install"]) => ok_or(ops::install_vm_parakeet(hive), 500),
        ("POST", ["api", "voice", "transcribe"]) => {
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Some(Res::err(400, "Invalid audio data")) }
            } else {
                req.body.clone()
            };
            ok_or(ops::transcribe_voice(hive, &data), 503)
        }
        ("GET", ["api", "tts", "status"]) => Res::json(&ops::tts_status(hive)),
        ("POST", ["api", "tts", "settings"]) => ok_or(ops::save_tts_settings(hive, b), 400),
        ("POST", ["api", "tts", "install"]) => ok_or(ops::install_vm_tts(hive), 500),
        ("GET", ["api", "tts", "unread"]) => Res::json(&ops::unread_tts_queue(hive, id_q(req, "task"))),
        ("POST", ["api", "tts", "speak"]) => match ops::synthesize_tts(hive, &s(&b["text"]), b["speed"].as_f64(), b["voice_id"].as_i64()) {
            Ok(wav) => Res::new(200, "audio/wav", wav).header("Cache-Control", "no-store"),
            Err(e) => Res::err(503, &e),
        },
        ("GET", ["api", "apps"]) => Res::json(&json!(ops::list_apps(hive))),
        ("POST", ["api", "apps"]) => ok_or(ops::save_app(hive, b), 400),
        ("PATCH", ["api", "apps", slug]) => ok_or(ops::update_app_meta(hive, slug, b), 400),
        ("POST", ["api", "apps", "import"]) => ok_or(ops::import_addon(hive, b), 400),
        ("DELETE", ["api", "apps", slug]) => {
            hive.db.run("delete from apps where slug=?", args!(slug));
            hive.bump();
            Res::json(&json!({"ok":true}))
        }
        ("GET", ["api", "apps", slug, "export"]) => ok_or(ops::export_addon(hive, slug), 404),
        ("GET", ["api", "apps", slug, "state"]) => {
            let after = id_q(req, "after");
            let read_state = || {
                let row = hive.db.get("select state_json, version from apps where slug=?", args!(slug))?;
                let ver = row["version"].as_i64().unwrap_or(1);
                (after <= 0 || ver > after).then(|| {
                    let st = serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}));
                    json!({"version": ver, "state": st})
                })
            };
            match if after > 0 { hive.wait_until(25_000, read_state) } else { read_state() } {
                Some(v) => Res::json(&v),
                None => match hive.db.get("select state_json, version from apps where slug=?", args!(slug)) {
                    Some(row) => Res::json(&json!({"version": row["version"], "state": serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}))})),
                    None => Res::err(404, "No such app."),
                },
            }
        }
        ("POST", ["api", "apps", slug, "state"]) => ok_or(ops::update_app_state(hive, slug, b), 400),
        // An app opened on its own has no task to steer, so its action starts a direct session.
        ("POST", ["api", "apps", slug, "action"]) => ok_or(ops::update_app_state(hive, slug, &b["state"]).and_then(|st| {
            let sess = hive.start_direct_session(&json!({"node": format!("{slug} app"), "prompt": ops::action_text(&format!("the \"{slug}\" app"), b, &st["state"]), "title": format!("{slug} app action")}))?;
            Ok(json!({"ok": true, "id": sess["request_id"], "task_id": sess["id"]}))
        }), 404),
        ("POST", ["api", "apps", slug, "tweak"]) => ok_or(hive.tweak_app(slug), 404),
        ("GET", ["app", slug]) => match hive.db.get("select html, state_json from apps where slug=?", args!(slug)) {
            Some(r) => Res::new(200, "text/html; charset=utf-8", with_kit(hive, &s(&r["html"]), json!({"app":slug,"state":serde_json::from_str::<Value>(&s(&r["state_json"])).unwrap_or(json!({}))})))
                .header("Content-Security-Policy", "default-src 'self' 'unsafe-inline' data: blob:; frame-src 'self' http://127.0.0.1:* http://localhost:* blob:; img-src 'self' data: blob: https: http://127.0.0.1:* http://localhost:*; media-src 'self' data: blob: https: http://127.0.0.1:* http://localhost:*; connect-src 'self' https: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* wss: blob: data:; form-action 'none'"),
            None => Res::err(404, "No such app."),
        },
        ("GET", ["api", "drafts"]) => Res::json(&if req.q("with_ts") == "1" {
            crate::hive::catchup_view::get_drafts_with_ts(&hive.db)
        } else {
            crate::hive::catchup_view::get_drafts(&hive.db)
        }),
        ("POST", ["api", "drafts"]) => ok_or(crate::hive::catchup_view::set_draft_at(hive, &s(&b["key"]), &s(&b["text"]), b["client_ts"].as_i64()), 400),
        ("GET", ["api", "files"]) => Res::json(&json!(project_browser::list_files_with_disk(hive, req.q("project")))),
        ("POST", ["api", "files"]) => {
            // JSON/base64 also works for extension uploads without multipart encoding.
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Some(Res::err(400, "Invalid attachment data")) }
            } else {
                req.body.clone()
            };
            if data.len() > 25 * 1024 * 1024 { return Some(Res::err(413, "Attachments must be 25 MB or smaller")); }
            let path = hive.save_file(if req.q("name").is_empty() { "upload" } else { req.q("name") }, &data, if req.q("node").is_empty() { "dashboard" } else { req.q("node") });
            if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(data.len() as u64) { return Some(Res::err(500, "Couldn't save attachment")); }
            Res::json(&json!({"path":path.to_string_lossy()}))
        }
        ("GET" | "HEAD", ["api", "files", .., fid]) => match hive.db.get("select * from files where id=?", args!(fid.parse::<i64>().unwrap_or(0))) {
            Some(f) => file_res(req, &hive.state.join("files").join(format!("{fid}-{}", s(&f["name"]))), &s(&f["name"])).unwrap_or_else(|_| Res::err(404, "file gone")),
            None if !fid.is_empty() && !fid.starts_with('.') && !fid.contains(['/', '\\']) && !fid.contains("..") => {
                let direct = hive.state.join("files").join(fid);
                if direct.is_file() { file_res(req, &direct, fid).unwrap_or_else(|_| Res::err(404, "file gone")) } else { Res::err(404, "no such file") }
            }
            None => Res::err(404, "no such file"),
        },
        ("GET" | "HEAD", ["api", "file-preview", ..]) => file_preview::handle(hive, req),
        ("GET", ["api", "browser", "proxy"]) => project_browser::handle_browser_proxy(hive, req),
        _ => return None,
    };
    Some(res)
}
