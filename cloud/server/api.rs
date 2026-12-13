//! Hive's HTTP API: dashboard, nodes, extension, Claude Code MCP, workspace IDE, and user sites.
use crate::{
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    ops::{self, Actor},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const DASHBOARD: &str = include_str!("../../product-design/web/index.html");
const KIT: &str = include_str!("../../product-design/web/hive-kit.html");
const ICON: &[u8] = include_bytes!("../../product-design/icon.png");
const MANIFEST: &str = r##"{"name":"Hive","short_name":"Hive","start_url":"./","display":"standalone","background_color":"#14110f","theme_color":"#14110f","icons":[{"src":"icon.png","sizes":"180x180","type":"image/png"}]}"##;

fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}
pub fn hash(t: &str) -> String {
    Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}
pub fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).ok();
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn token(req: &Req) -> String {
    req.headers
        .get("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .map(String::from)
        .or_else(|| req.cookie("hive"))
        .unwrap_or_else(|| req.q("key").into())
}
fn valid(hive: &Hive, t: &str) -> bool {
    !t.is_empty() && hive.db.get("select 1 from tokens where hash=?", args!(hash(t))).is_some()
}
fn authed(hive: &Hive, req: &Req) -> bool {
    valid(hive, &token(req))
}
fn session_cookie(token: &str) -> String {
    format!("hive={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000")
}
/// A read-only pass to Hive's stored files, derived from a sign-in and good for nothing else. A task view's sandboxed
/// frame sends no cookie, so its `/api/files/` links carry this instead of Hive's token.
fn file_key(token_hash: &str) -> String {
    hash(&format!("files:{token_hash}"))
}
/// A task view or mini-app as served: Hive's Design Kit and SDK come first (so the page's own styles win), told which
/// task or app this is and the state its controls were left in.
fn with_kit(html: &str, about: Value) -> String {
    format!("<!doctype html>{}{html}", KIT.replace("/*hive*/{}", &about.to_string().replace('<', "\\u003c")))
}
/// A stored file, or only the slice a `Range: bytes=a-b` request asks for, read from disk without loading the rest:
/// Safari and the Mac app only play video they can seek this way.
fn file_res(req: &Req, path: &std::path::Path, name: &str) -> std::io::Result<Res> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len();
    let span = req.headers.get("range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split_once('-')).and_then(|(a, b)| match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) => Some((a, (b + 1).min(total))),
        (Ok(a), Err(_)) => Some((a, total)),
        (Err(_), Ok(n)) => Some((total.saturating_sub(n), total)),
        _ => None,
    });
    let span = span.filter(|(a, b)| a < b);
    let (start, end) = span.unwrap_or((0, total));
    let mut body = vec![0; (end - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut body)?;
    let res = Res::new(if span.is_some() { 206 } else { 200 }, mime(name), body).header("Accept-Ranges", "bytes").header("Content-Disposition", &format!("inline; filename=\"{name}\""));
    Ok(if span.is_some() { res.header("Content-Range", &format!("bytes {start}-{}/{total}", end - 1)) } else { res })
}
fn phone_token_matches(hive: &Hive, candidate: &str) -> bool {
    let k = std::fs::read_to_string(hive.state.join("phone-token")).unwrap_or_default();
    !k.is_empty() && !candidate.is_empty() && candidate == k
}
fn phones(hive: &Hive, req: &Req) -> bool {
    phone_token_matches(hive, &token(req))
}
fn new_token(hive: &Hive, node: &str) -> String {
    let t = random(24);
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", args!(hash(&t), node, now()));
    t
}

fn owners(hive: &Hive, req: &Req) -> bool {
    if !req.peer.starts_with("127.0.0.1") || req.headers.contains_key("x-forwarded-for") {
        return false;
    }
    let host = req.headers.get("host").map(String::as_str).unwrap_or("");
    let (name, port) = match host.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map(|(n, p)| (n, p.trim_start_matches(':'))).unwrap_or((v6, "")),
        None => host.split_once(':').unwrap_or((host, "")),
    };
    ["127.0.0.1", "localhost", "::1"].contains(&name.to_ascii_lowercase().as_str())
        && hive.local.rsplit(':').next() == Some(port)
}

fn phone_pairing(hive: &Arc<Hive>) -> Result<(String, String), Res> {
    let id = crate::p2p::endpoint_id(&hive.state)
        .ok_or_else(|| Res::err(409, "Hive Server P2P ID isn't ready yet; try again in a moment."))?;
    let f = hive.state.join("phone-token");
    let key = std::fs::read_to_string(&f).ok().filter(|k| k.len() >= 40).unwrap_or_else(|| {
        let k = random(32);
        crate::private(&f, &k);
        k
    });
    hive.start_phone();
    Ok((format!("iroh://{id}"), key))
}

fn ok_or(r: Result<Value, String>, code: u16) -> Res {
    match r {
        Ok(v) => Res::json(&v),
        Err(e) => Res::err(code, &e),
    }
}

fn audit_folder(hive: &Hive, folder: &str, project: &str) -> Option<String> {
    let f = folder.trim();
    if !f.is_empty() && std::path::Path::new(f).is_dir() {
        return Some(f.into());
    }
    let p = project.trim();
    if !p.is_empty() {
        if let Some(path) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(path)!=''", args!(p))
            .map(|r| s(&r["path"])).filter(|x| std::path::Path::new(x).is_dir())
        {
            return Some(path);
        }
        if let Ok(d) = hive.project_dir(p) {
            if d.is_dir() { return Some(d.to_string_lossy().into_owned()); }
        }
    }
    if let Some(r) = hive.repo.as_deref().filter(|r| r.is_dir()) {
        return Some(r.to_string_lossy().into_owned());
    }
    hive.db.all("select path from projects where trim(path)!='' order by updated desc limit 5", &[])
        .into_iter().map(|r| s(&r["path"])).find(|x| std::path::Path::new(x).is_dir())
}

fn all_active_rules(hive: &Hive) -> Vec<Value> {
    hive.db.all("select * from rules where active=1 order by id", &[])
}

fn enrich_rules(hive: &Hive, rows: Vec<Value>, folder: &str, project: &str) -> Vec<Value> {
    let mut out: Vec<Value> = rows.into_iter().map(ops::hydrate_rule).collect();
    let mut refs_map = audit_folder(hive, folder, project)
        .map(|dir| hive_protocol::rules::scan_rule_refs(&dir, &out).0)
        .unwrap_or_default();
    for r in &mut out {
        let rid = r["id"].as_i64().unwrap_or(0);
        r["code_refs"] = json!(refs_map.remove(&rid).unwrap_or_default());
    }
    out
}

fn safe_origin_and_host(req: &Req) -> bool {
    if let Some(host) = req.headers.get("host").map(String::as_str).filter(|h| !h.is_empty()) {
        let name = match host.strip_prefix('[') {
            Some(v6) => v6.split_once(']').map(|(n, _)| n).unwrap_or(v6),
            None => host.split_once(':').map(|(n, _)| n).unwrap_or(host),
        }
        .to_ascii_lowercase();
        let allowed_host = matches!(name.as_str(), "127.0.0.1" | "localhost" | "::1")
            || (req.peer.starts_with("iroh:") && name == "hive");
        if !allowed_host {
            return false;
        }
    }
    if let Some(origin) = req.headers.get("origin").map(String::as_str).filter(|o| !o.is_empty()) {
        let low = origin.to_ascii_lowercase();
        let ok = low == "null"
            || low.starts_with("http://127.0.0.1")
            || low.starts_with("http://localhost")
            || low.starts_with("http://[::1]")
            || low.starts_with("chrome-extension://")
            || low.starts_with("safari-web-extension://")
            || low.starts_with("moz-extension://");
        if !ok {
            return false;
        }
    }
    true
}

pub fn handle(hive: &Arc<Hive>, req: Req) -> Res {
    if !safe_origin_and_host(&req) {
        return Res::err(403, "Forbidden origin or host header (DNS rebinding / CSRF blocked).");
    }
    let parts: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    let m = req.method.as_str();
    match (m, parts.as_slice()) {
        ("GET", [""]) => return Res::new(200, "text/html; charset=utf-8", DASHBOARD),
        ("GET", ["inter.woff2"]) => {
            return Res::new(200, "font/woff2", include_bytes!("../../product-design/inter.woff2").as_slice())
                .header("Access-Control-Allow-Origin", "*")
        }
        ("GET", ["chat.js"]) => {
            return Res::new(200, "text/javascript", include_str!("../../product-design/web/chat.js"))
        }
        ("GET", ["icon.png"]) => return Res::new(200, "image/png", ICON),
        ("GET", ["manifest.json"]) => return Res::new(200, "application/manifest+json", MANIFEST),
        ("GET", ["health"]) => return Res::json(&json!({"ok":true,"version":hive.version})),
        ("POST", ["api", "login"]) => {
            let b = req.json();
            let supplied = s(&b["token"]);
            let ok = owners(hive, &req)
                || authed(hive, &req)
                || valid(hive, &supplied)
                || phones(hive, &req)
                || phone_token_matches(hive, &supplied);
            if !ok {
                return Res::err(403, "Open your dashboard on your Hive Server or pair with a Hive pairing link.");
            }
            return Res::json(&json!({"ok":true})).header("Set-Cookie", &session_cookie(&new_token(hive, "dashboard")));
        }
        ("GET", ["phone", "device"]) => {
            if !phones(hive, &req) {
                return Res::err(401, "Invalid iPhone key.");
            }
            let accept = hive_phone::accept(req.headers.get("sec-websocket-key").map(String::as_str).unwrap_or(""));
            let mut res = Res::new(101, "", "")
                .header("Upgrade", "websocket")
                .header("Connection", "Upgrade")
                .header("Sec-WebSocket-Accept", &accept);
            let (ver, bld) = (
                req.headers.get("x-hive-version").cloned().unwrap_or_default(),
                req.headers.get("x-hive-build").and_then(|v| v.parse().ok()).unwrap_or(0),
            );
            res.upgrade = Some(Box::new(move |conn| hive_phone::device(conn, ver, bld)));
            return res;
        }
        ("POST", ["phone", "bootstrap", dev]) => {
            return if !phones(hive, &req) {
                Res::err(401, "Invalid iPhone key.")
            } else {
                match hive_phone::bootstrap::save(&hive.state, dev, &req.body) {
                    Ok(()) => Res::json(&json!({"ok":true})),
                    Err(e) => Res::err(409, e),
                }
            }
        }
        ("POST", ["mcp", t]) => {
            return match hive.mcp(t, &req.json()) {
                Err(e) => Res::err(404, &e),
                Ok(Some(v)) => Res::json(&v),
                Ok(None) => Res::new(202, "application/json", ""),
            }
        }
        ("GET" | "DELETE", ["mcp", _]) => return Res::new(405, "application/json", "").header("Allow", "POST"),
        ("POST", ["api", "pair"] | ["api", "pair", "p2p"] | ["api", "pair", "tailnet"] | ["api", "pair", "phone"] | ["api", "phone", "tailnet"]) => {
            let b = req.json();
            let allowed = owners(hive, &req) || crate::p2p::verify_pair_code(&hive.state, &s(&b["code"]));
            if !allowed {
                return Res::err(403, "Invalid or expired pairing code. Get a fresh link from Hive → Devices.");
            }
            if parts.contains(&"phone") {
                return phone_pairing(hive)
                    .map(|(u, t)| Res::json(&json!({"url":u,"token":t,"endpoint_id":crate::p2p::endpoint_id(&hive.state)})))
                    .unwrap_or_else(|e| e);
            }
            return Res::json(&json!({
                "token": new_token(hive, &format!("{}:{}", s(&b["kind"]), s(&b["name"]))),
                "endpoint_id": crate::p2p::endpoint_id(&hive.state)
            }));
        }
        ("GET", ["api", "server", "backup"]) => {
            if !(owners(hive, &req) || authed(hive, &req)) {
                return Res::err(403, "Owner only.");
            }
            return match crate::migrate::export(&hive.db) {
                Ok(b) => Res::new(200, "application/vnd.sqlite3", b)
                    .header("Content-Disposition", "attachment; filename=\"hive-backup.db\""),
                Err(e) => Res::err(500, &e),
            };
        }
        _ => {}
    }
    let file_pass = matches!((m, parts.as_slice()), ("GET", ["api", "files", key, _]) if hive.db.all("select hash from tokens", &[]).iter().any(|r| file_key(&s(&r["hash"])) == *key));
    // A link that carries the key (the desktop apps open views and apps this way) trades it for the HttpOnly cookie at
    // once, so the page's own scripts never see Hive's token while its SDK can still reach this view's endpoints.
    if m == "GET" && valid(hive, req.q("key")) && matches!(parts.as_slice(), ["app", _] | ["api", "tasks" | "objects", _, "view"]) {
        return Res::new(302, "text/plain", "").header("Location", &req.path).header("Set-Cookie", &session_cookie(req.q("key")));
    }
    if !(file_pass || authed(hive, &req)) {
        return Res::err(401, "Sign in to Hive first.");
    }
    let (b, id) = (req.json(), |i: usize| parts.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0));
    match (m, parts.as_slice()) {
        ("GET", ["api", "me"]) => Res::json(&json!({"ok":true,"version":hive.version})),
        ("GET", ["api", "pair", "ticket"]) => ok_or(crate::p2p::pair_ticket(&hive.state, false), 503),
        ("POST", ["api", "pair", "ticket"]) => ok_or(crate::p2p::pair_ticket(&hive.state, true), 503),
        ("GET", ["api", "server", "info"]) => Res::json(&json!({"address":crate::p2p::address(&hive.state),"endpoint_id":crate::p2p::endpoint_id(&hive.state),"os":std::env::consts::OS,"engine":hive.engine_name(),"version":hive.version})),
        ("POST", ["api", "server", "restore"]) => ok_or(crate::migrate::restore(&hive.state, &req.body).map(|()| json!({"ok":true})), 400),
        ("POST", ["api", "requests"]) => {
            let text = s(&b["text"]); if text.trim().is_empty() { return Res::err(400, "Say what you want."); }
            let (node, agent, c) = (s(&b["node"]), s(&b["agent"]), &b["context"]);
            if !agent.trim().is_empty() {
                let reply = "Staying in source session; use hand_off with relevant context only if you need Hive's orchestrator or another device.";
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external',?)", args!(now(), node.clone(), agent, text, c.clone(), reply));
                let site = if !s(&c["site"]).is_empty() { crate::db::memory::normalize_host(&s(&c["site"])) } else { crate::db::memory::normalize_host(&s(&c["url"])) };
            let rules = ops::rules_for(hive, &[node], &site, &s(&c["app"]), &s(&c["folder"]), &s(&c["project"]));
                return Res::json(&json!({"id":rid,"status":"external","reply":reply,"tasks":[],"rules":rules}));
            }
            let rid = hive.owner_request(&node, &text, c);
            if req.q("wait") != "1" { return Res::json(&json!({"id":rid})); }
            hive.wait_until(430_000, || hive.db.get("select * from requests where id=? and status not in ('new','planning')", args!(rid)));
            let r = hive.db.get("select * from requests where id=?", args!(rid)).unwrap_or(json!({}));
            let tasks = hive.db.all("select id,title,quote,status from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who in ('owner','orchestrator'))", args!(rid));
            let site = if !s(&c["site"]).is_empty() { crate::db::memory::normalize_host(&s(&c["site"])) } else { crate::db::memory::normalize_host(&s(&c["url"])) };
            let rules = ops::rules_for(hive, &[node], &site, &s(&c["app"]), &s(&c["folder"]), &s(&c["project"]));
            Res::json(&json!({"id":rid,"status":r["status"],"reply":r["reply"],"tasks":tasks,"rules":rules}))
        }
        ("GET", ["api", "requests", _]) => match hive.db.get("select id,status,reply from requests where id=?", args!(id(2))) {
            Some(r) => Res::json(&json!({"request":r,"tasks":hive.db.all("select id,title,status,outcome,why,need from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who in ('owner','orchestrator'))", args!(id(2)))})),
            None => Res::err(404, "There is no such request."),
        },
        ("GET", ["api", "instructions", name]) => match hive.prompt(name) { Some(t) => Res::json(&json!({"text":t})), None => Res::err(404, "No such instructions.") },
        ("PUT", ["api", "instructions", name]) => ok_or(hive.set_prompt(name, &s(&b["text"])).map(|()| json!({"ok":true})), 400),
        ("GET", ["api", "models"]) => {
            let catalog: serde_json::Map<String, Value> = ["codex", "claude", "antigravity"]
                .into_iter()
                .map(|p| (p.into(), json!(hive.provider_models(p))))
                .collect();
            Res::json(&json!(catalog))
        }
        ("GET", ["api", "orchestrator"]) if req.q("page") == "recent" => {
            let mut rows = hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id<?1 and (?2='' or l.request_id in (select id from requests where json_extract(context,'$.folder')=?2)) and l.agent_id=0 and l.who not in ('context','check','diff') and (l.task_id=0 or l.who in ('hive','worker','handoff')) and (l.task_id>0 or l.request_id=0 or coalesce((select agent from requests where id=l.request_id),'')='') order by l.id desc limit 25", args!(req.q("before").parse::<i64>().unwrap_or(i64::MAX), req.q("folder")));
            rows.reverse(); Res::json(&json!(rows))
        }
        ("GET", ["api", "orchestrator"]) => Res::json(&json!(hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id>?1 and (?2='' or l.request_id in (select id from requests where json_extract(context,'$.folder')=?2)) and l.agent_id=0 and l.who not in ('context','check','diff') and (l.task_id=0 or l.who in ('hive','worker','handoff')) and (l.task_id>0 or l.request_id=0 or coalesce((select agent from requests where id=l.request_id),'')='') order by l.id limit 2000", args!(id_q(&req, "after"), req.q("folder"))))),
        ("GET", ["api", "state"]) => {
            let planning_folders = hive.planning_folders();
            let mut tasks = hive.db.all(r#"select t.id,t.request_id,t.project,t.title,t.quote,t.nodes,t.level,
                case when t.status='working' and a.status='idle' then 'idle' else t.status end as status,
                t.agent_id,coalesce(a.role,'') as agent_role,coalesce(a.kind,'') as agent_kind,coalesce(a.name,'') as agent_name,
                t.outcome,t.why,t.need,t.at,t.updated,t.every,t.depends_on,t.continue_agent,t.external_ref,t.progress,t.provider,
                coalesce(t.mode,'worker') as mode,case when length(coalesce(t.view_html,''))>0 then 1 else 0 end as has_view,coalesce(t.view_rev,0) as view_rev,
                case when t.agent_id>0 then (select count(*) from calls where agent_id=t.agent_id) else 0 end as tool_calls,
                case when t.agent_id>0 then (select count(*) from calls where agent_id=t.agent_id and status='failed') else 0 end as tool_errors,
                (select count(*) from log where task_id=t.id and who='check' and lower(text) like 'pass%') as checks_passed,
                (select count(*) from log where task_id=t.id and who='check' and lower(text) not like 'pass%') as checks_failed,
                coalesce((select text from log where task_id=t.id and who='diff' order by id desc limit 1),'') as diff_stat,
                (select text from log where task_id=t.id and who='context' order by id desc limit 1) as context_inject,
                (select max(id) from log where task_id=t.id and agent_id>0 and who in ('agent','done','needs you')) as latest_message,
                substr(l.text,1,240) as last_log, l.who as last_log_who
                from tasks t left join agents a on a.id=t.agent_id
                left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','progress','needs you','done')
                    and text not like '%{"%' order by id desc limit 1)
                where coalesce(t.quote,'')!='Imported session' and (t.status!='done' or t.id in
                    (select id from tasks where status='done' and coalesce(quote,'')!='Imported session' order by updated desc, id desc limit 40))
                order by t.id desc"#, &[]);
            for task in &mut tasks {
                for key in ["progress", "last_log", "need", "outcome"] {
                    if let Some(text) = task[key].as_str() {
                        task[key] = json!(ops::summary_text(text));
                    }
                }
                task["context_inject"] = task["context_inject"]
                    .as_str()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or(Value::Null);
            }
            Res::json(&json!({
                "version": hive.version, "planning": !planning_folders.is_empty(), "planning_folders": planning_folders, "projects": ops::list_projects(hive), "planner_usage": hive.db.usage_for(0), "locks": hive.locks(), "now": now(),
                "tasks": tasks,
                "approvals": ops::list_approvals(hive, "pending"),
                "rules": enrich_rules(hive, all_active_rules(hive), "", ""),
                "objects": ops::list_objects(hive, "", "", "", "", 60),
                "notes": ops::list_objects(hive, "note", "", "", "", 120),
                "nudges": ops::list_objects(hive, "nudge", "", "open", "", 6),
                "object_kinds": ops::object_kinds_summary(hive),
                "apps": ops::list_apps(hive),
                "agents": hive.db.all("select a.*, t.title from agents a left join tasks t on t.id=a.task_id where (a.kind!='claude' or exists (select 1 from tasks real where real.agent_id=a.id and coalesce(real.quote,'')!='Imported session')) and (a.status in ('working','idle') or exists (select 1 from tasks q where q.agent_id=a.id and q.status='queued')) order by a.id desc", &[]),
                "nodes": hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version from nodes order by seen desc", &[]),
                "requests": if req.q("view") == "dashboard" { vec![] } else { hive.db.all("select * from requests order by id desc limit 30", &[]) },
            }))
        }
        ("GET", ["api", "projects"]) => Res::json(&json!(ops::list_projects(hive))),
        ("POST", ["api", "projects"]) => ok_or(ops::upsert_project_full(hive, Actor::owner(), &s(&b["slug"]), &s(&b["title"]), &s(&b["summary"]), b.get("default_nodes"), b["path"].as_str(), b["node"].as_str()), 400),
        ("DELETE", ["api", "projects", slug]) => { hive.db.run("delete from projects where slug=?", args!(slug)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "projects", slug, "sweep"]) => {
            if !b["enabled"].as_bool().unwrap_or(true) {
                hive.db.run("update tasks set status='dropped', every=0, updated=? where lower(project)=lower(?) and every>0 and title like 'Weekly tech-debt%'", args!(now(), slug));
                hive.bump();
                return Res::json(&json!({"ok":true,"enabled":false}));
            }
            let tid = ops::ensure_project_sweep(hive, slug, b["run_now"].as_bool().unwrap_or(false));
            hive.bump();
            Res::json(&json!({"ok":true,"enabled":true,"task":tid}))
        }
        ("POST", ["api", "projects", slug, "sync"]) => ok_or(hive.project_dir(slug).and_then(|dir| {
            let res = hive_protocol::sync::apply(&dir, &b)?;
            ops::touch_project(hive, slug, &json!(["vm"]));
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
        ("GET", ["api", "inspect"]) => ok_or(ops::inspect(hive, req.q("kind"), id_q(&req, "id"), req.q("name")), 400),
        ("GET", ["api", "tasks"]) => Res::json(&json!(if !req.q("session").is_empty() {
            ops::session_tasks(hive, req.q("session"), req.q("open") == "1")
        } else {
            hive.db.all("select * from tasks where status=? order by updated desc limit 200", args!(if req.q("status").is_empty() { "done" } else { req.q("status") }))
        })),
        ("GET", ["api", "tasks", _]) => {
            let task = hive.db.get("select t.*, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(id(2)));
            let usage = task.as_ref().and_then(|t| t["agent_id"].as_i64()).and_then(|aid| hive.db.usage_for(aid));
            Res::json(&json!({"task":task,"usage":usage,"receipt":ops::task_receipt(hive, id(2)),"log":hive.db.all("select * from log where id>?2 and (task_id=?1 or (task_id=0 and request_id>0 and request_id=(select request_id from tasks where id=?1) and who like 'owner%')) and who not in ('orchestrator input','session configuration','tool result','monitor') order by id limit 2000", args!(id(2), id_q(&req, "after")))}))
        }
        ("POST", ["api", "tasks"]) => {
            let req_id = b["request"].as_i64().unwrap_or(0);
            if let Some(items) = b["tasks"].as_array() {
                let mut ids = Vec::new();
                let mut created = Vec::new();
                for item in items {
                    let title = s(&item["title"]).trim().to_string();
                    if title.is_empty() { continue; }
                    let mut m = item.clone();
                    for k in ["project", "mode", "nodes", "level", "provider", "model", "effort", "agent", "replaces", "depends_on"] {
                        if m[k].is_null() && !b[k].is_null() { m[k] = b[k].clone(); }
                    }
                    if m["quote"].is_null() { m["quote"] = json!(title.clone()); }
                    let tid = hive.add_task(req_id, &m);
                    ids.push(tid);
                    created.push(json!({"id": tid, "title": title}));
                }
                if ids.is_empty() { return Res::err(400, "Give at least one task with a title."); }
                Res::json(&json!({"id": ids[0], "ids": ids, "tasks": created}))
            } else {
                Res::json(&json!({"id": hive.add_task(req_id, &b)}))
            }
        }
        ("POST", ["api", "tasks", _, "grant"]) => ok_or(ops::grant_nodes(hive, Actor::owner(), id(2), &crate::hive::list(&b["nodes"])).map(|n| json!({"ok":true,"nodes":n})), 400),
        ("POST", ["api", "tasks", _, "message"]) => ok_or(hive.message_task(id(2), 0, &s(&b["text"]), "owner").map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "progress"]) => {
            let tid = id(2);
            let Some(row) = hive.db.get("select agent_id from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
            let aid = row["agent_id"].as_i64().unwrap_or(0);
            let (who, txt, prog) = (if s(&b["who"]).is_empty() { "agent".into() } else { s(&b["who"]) }, s(&b["text"]), s(&b["progress"]));
            if !txt.trim().is_empty() { hive.log(aid, tid, 0, &who, &txt); }
            let p = if !prog.trim().is_empty() { ops::summary_text(&prog).to_owned() }
                else if matches!(who.as_str(), "command" | "tool-item" | "tool") { String::new() }
                else { hive_protocol::short(ops::summary_text(&txt), 240) };
            if !p.trim().is_empty() { hive.db.run("update tasks set progress=?, updated=? where id=?", args!(p, now(), tid)); }
            else { hive.db.run("update tasks set updated=? where id=?", args!(now(), tid)); }
            if aid > 0 { hive.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); }
            hive.bump();
            Res::json(&json!({"ok":true}))
        }
        ("POST", ["api", "tasks", _, "end"]) => ok_or(hive.end_task(id(2), &b).map(|()| json!({"ok":true})), 400),
        ("POST", ["api", "tasks", _, "drop"]) => { hive.drop_task(id(2)); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "tasks", _, "start"]) => ok_or(hive.start_now(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "action"]) => ok_or(hive.view_action(id(2), &b), 409),
        ("GET" | "POST", ["api", "tasks", _, "state"]) => ok_or(ops::task_state(hive, id(2), if m == "GET" { &Value::Null } else { &b }).map(|st| json!({"state":st})), 404),
        ("POST", ["api", "tasks", _, "use_interface"]) => ok_or(ops::use_interface(hive, id(2), &s(&b["slug"]), &b["state"]).map(|m| json!({"ok":true,"message":m})), 400),
        // The agent's own page, locked down: it reaches nothing but Hive's stored files, Hive's font, and this task's action and state.
        ("GET", ["api", "tasks", _, "view"]) => match hive.db.get("select view_html, view_state from tasks where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() => {
                let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                let html = s(&r["view_html"]).replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(&req)))));
                Res::new(200, "text/html; charset=utf-8", with_kit(&html, json!({"task":tid,"state":serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}))})))
                    .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: {host}/api/files/; media-src blob: {host}/api/files/; font-src data: {host}/inter.woff2; connect-src {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state; form-action 'none'"))
            }
            _ => Res::err(404, "No HTML dashboard for this task yet."),
        },
        ("PUT" | "POST", ["api", "tasks", _, "view"]) => ok_or(ops::set_task_view(hive, id(2), &s(&b["html"]), &b["state"]).map(|m| json!({"ok":true,"message":m})), 400),
        ("GET", ["api", "sessions"]) => Res::json(&json!(ops::list_sessions(hive))),
        ("POST", ["api", "sessions"]) => ok_or(hive.start_direct_session(&b), 400),
        ("GET", ["api", "addons", "marketplace"]) => Res::json(&ops::search_addons(req.q("q"))),
        ("POST", ["api", "addons", "install"]) => ok_or(ops::install_addon(hive, &s(&b["slug"])), 400),
        ("GET", ["api", "voice", "status"]) => Res::json(&ops::voice_status(hive)),
        ("POST", ["api", "voice", "settings"]) => ok_or(ops::save_voice_settings(hive, &b), 400),
        ("POST", ["api", "voice", "install"]) => ok_or(ops::install_vm_parakeet(hive), 500),
        ("POST", ["api", "voice", "transcribe"]) => {
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Res::err(400, "Invalid audio data") }
            } else { req.body.clone() };
            ok_or(ops::transcribe_voice(hive, &data), 503)
        }
        ("GET", ["api", "apps"]) => Res::json(&json!(ops::list_apps(hive))),
        ("POST", ["api", "apps"]) => ok_or(ops::save_app(hive, &b), 400),
        ("POST", ["api", "apps", "import"]) => ok_or(ops::import_addon(hive, &b), 400),
        ("DELETE", ["api", "apps", slug]) => { hive.db.run("delete from apps where slug=?", args!(slug)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("GET", ["api", "apps", slug, "export"]) => ok_or(ops::export_addon(hive, slug), 404),
        ("GET", ["api", "apps", slug, "state"]) => {
            let after = id_q(&req, "after");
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
        ("POST", ["api", "apps", slug, "state"]) => ok_or(ops::update_app_state(hive, slug, &b), 400),
        // An app opened on its own has no task to steer, so what its controls ask for becomes a new request for the orchestrator.
        ("POST", ["api", "apps", slug, "action"]) => ok_or(ops::update_app_state(hive, slug, &b["state"]).map(|st| json!({"ok":true,"id":hive.owner_request(&format!("{slug} app"), &ops::action_text(&format!("the \"{slug}\" app"), &b, &st["state"]), &json!({"interface":slug}))})), 404),
        ("POST", ["api", "apps", slug, "tweak"]) => ok_or(hive.tweak_app(slug), 404),
        ("GET", ["app", slug]) => match hive.db.get("select html, state_json from apps where slug=?", args!(slug)) {
            Some(r) => Res::new(200, "text/html; charset=utf-8", with_kit(&s(&r["html"]), json!({"app":slug,"state":serde_json::from_str::<Value>(&s(&r["state_json"])).unwrap_or(json!({}))})))
                .header("Content-Security-Policy", "default-src 'self' 'unsafe-inline' data: blob:; connect-src 'self'"),
            None => Res::err(404, "No such app."),
        },
        ("GET", ["api", "changelog"]) => {
            let changes = hive.repo.as_deref().map(|r| crate::vm::recent_changes(r, "", 10)).unwrap_or_default();
            Res::json(&json!({"commit": hive.version, "changes": changes}))
        }
        ("GET", ["api", "log"]) => Res::json(&json!(hive.db.all("select * from log where id > ? and (?=0 or request_id=?) order by id desc limit ?", args!(id_q(&req, "after"), id_q(&req, "request"), id_q(&req, "request"), req.q("limit").parse::<i64>().unwrap_or(300))))),
        ("GET", ["api", "rules"]) => {
            let base = if [req.q("site"), req.q("folder"), req.q("app"), req.q("node"), req.q("project")].iter().all(|x| x.is_empty()) {
                all_active_rules(hive)
            } else {
                ops::rules_for(hive, &[req.q("node").into()], req.q("site"), req.q("app"), req.q("folder"), req.q("project"))
            };
            Res::json(&json!(enrich_rules(hive, base, req.q("folder"), req.q("project"))))
        }
        ("GET", ["api", "rules", "orphans"]) => {
            let all_rules = hive.db.all("select id, active, when_json from rules order by id", &[]);
            let orphans = audit_folder(hive, req.q("folder"), req.q("project"))
                .map(|dir| hive_protocol::rules::scan_rule_refs(&dir, &all_rules).1)
                .unwrap_or_default();
            Res::json(&json!(orphans))
        }
        ("POST", ["api", "rules", _, "override"]) => ok_or(ops::override_rule(hive, id(2)), 404),
        ("POST", ["api", "audit", "intent"]) => {
            let req_folder = s(&b["folder"]);
            if !req_folder.trim().is_empty() && !std::path::Path::new(req_folder.trim()).is_dir() {
                return Res::err(400, "Folder does not exist.");
            }
            let folder = audit_folder(hive, &req_folder, &s(&b["project"])).unwrap_or_default();
            let active_ids: Vec<i64> = hive.db.all("select id from rules where active=1 order by id", &[])
                .into_iter().filter_map(|r| r["id"].as_i64()).collect();
            let findings = if folder.is_empty() { vec![] } else { hive_protocol::rules::intent_audit(&folder, &active_ids) };
            let scope = if folder.is_empty() { String::new() } else { format!("folder:{}", hive_protocol::canonical_folder(&folder)) };
            let mut counts = serde_json::Map::new();
            for f in &findings {
                let k = s(&f["kind"]);
                let n = counts.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
                counts.insert(k, json!(n));
            }
            let mut obj = json!({
                "kind": "intent_audit",
                "scope": scope,
                "status": if findings.is_empty() { "clean" } else { "open" },
                "title": format!("Intent audit: {} finding{}", findings.len(), if findings.len() == 1 { "" } else { "s" }),
                "data": {
                    "folder": folder,
                    "total": findings.len(),
                    "counts": counts,
                    "findings": findings.iter().take(200).cloned().collect::<Vec<_>>(),
                }
            });
            if let Some(eid) = hive.db.get("select id from objects where kind='intent_audit' and lower(scope)=lower(?) order by updated desc limit 1", args!(scope)).and_then(|r| r["id"].as_i64()) {
                obj["id"] = json!(eid);
            }
            let _ = ops::put_object(hive, &obj);
            Res::json(&json!({"ok": true, "folder": folder, "findings": findings}))
        }
        ("GET", ["api", "audit", "eggbot"]) => Res::json(&ops::eggbot_report(hive)),
        ("GET", ["api", "sync", "peer"]) => Res::json(&ops::sync_peer_export(hive, req.q("since").parse::<i64>().unwrap_or(0))),
        ("POST", ["api", "sync", "peer"]) => Res::json(&ops::sync_peer_import(hive, &b)),
        ("GET", ["api", "approvals"]) => Res::json(&json!(ops::list_approvals(hive, req.q("status")))),
        ("POST", ["api", "approvals", aid, "decide"]) => ok_or(ops::decide_approval(hive, aid, &b), 400),
        ("POST", ["api", "rules"]) => ok_or(ops::add_rule_replacing(hive, &s(&b["text"]), &s(&b["quote"]), &s(&b["scope"]), b["replaces"].as_i64().unwrap_or(0)).map(|rid| { ops::set_rule_meta(hive, rid, &s(&b["check_cmd"]), &b["when"]); json!({"id":rid}) }), 400),
        ("PUT" | "PATCH", ["api", "rules", _]) => ok_or(ops::update_rule(hive, Actor::owner(), id(2), b.get("text").and_then(Value::as_str), b.get("scope").and_then(Value::as_str)).map(|r| { if b.get("check_cmd").is_some() || b.get("when").is_some() { ops::set_rule_meta(hive, id(2), &s(&b["check_cmd"]), &b["when"]); } r }), 400),
        ("DELETE", ["api", "rules", _]) => ok_or(ops::delete_rule(hive, Actor::owner(), id(2)).map(|()| json!({"ok":true})), 403),
        ("POST", ["api", "rules", "telemetry"]) => {
            let ids: Vec<i64> = b["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            let passed = b["passed"].as_bool().unwrap_or(true);
            let trigger = { let t = s(&b["trigger"]); if t.trim().is_empty() { "on_prompt".into() } else { t } };
            let (mut tid, mut aid) = (b["task_id"].as_i64().unwrap_or(0), 0i64);
            if tid > 0 {
                aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
            } else {
                let raw = s(&b["session"]);
                let raw = raw.trim();
                if !raw.is_empty() {
                    let bare = raw.split_once(':').map(|(_, r)| r).unwrap_or(raw);
                    if let Some(row) = hive.db.get(
                        "select t.id, t.agent_id from tasks t join agents a on a.id=t.agent_id where (a.name=?1 or a.name in (?2,'claude:'||?2,'codex:'||?2,'antigravity:'||?2,'cursor:'||?2,'gemini:'||?2)) and t.status in ('working','open','idle') order by t.updated desc, t.id desc limit 1",
                        args!(raw, bare),
                    ) {
                        tid = row["id"].as_i64().unwrap_or(0);
                        aid = row["agent_id"].as_i64().unwrap_or(0);
                    }
                }
            }
            ops::record_rule_telemetry(hive, &ids, passed);
            ops::record_context_inject(hive, tid, aid, &trigger, &ids, &s(&b["note"]));
            Res::json(&json!({"ok":true,"task_id":tid,"rules":ids.len()}))
        }
        ("GET", ["api", "phone", "bootstrap", dev]) => { hive_phone::seen(&hive.state, dev); match hive_phone::bootstrap::load(&hive.state, dev) { Ok(Some(bytes)) => Res::new(200, "application/x-plist", bytes).header("Cache-Control", "no-store"), Ok(None) => Res::err(404, "No saved pairing identity."), Err(e) => Res::err(400, e) } }
        ("POST", ["api", "phone", "bootstrap", dev]) => match hive_phone::bootstrap::save(&hive.state, dev, &req.body) { Ok(()) => phone_pairing(hive).map(|(u, t)| Res::json(&json!({"url":u,"token":t,"developerDevice":dev})).header("Cache-Control", "no-store")).unwrap_or_else(|e| e), Err(e) => Res::err(409, e) },
        ("GET", ["api", "phone"]) => Res::json(&hive_phone::status(&hive.state)),
        ("POST", ["api", "phone", "passcode"]) => match hive_phone::save_passcode(&hive.state, &s(&b["passcode"])) { Ok(()) => Res::json(&hive_phone::status(&hive.state)), Err(e) => Res::err(409, &e) },
        ("PUT", ["api", "nodes", node, "name"]) => {
            let name = b["name"].as_str().unwrap_or("").trim();
            if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) { return Res::err(400, "Use 1-64 characters."); }
            match hive.db.get("update nodes set display_name=? where id=? returning id, display_name as name", args!(name, node)) { Some(r) => { hive.bump(); Res::json(&r) } None => Res::err(404, "Device not found") }
        }
        ("DELETE", ["api", "nodes", node]) => { hive.db.run("delete from tokens where node=? or node_id=?", args!(node, node)); hive.db.run("delete from nodes where id=?", args!(node)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("GET", ["api", "memory"]) => ok_or(ops::memory(hive, &if req.q("q").is_empty() { json!({"action":"get","tier":req.q("tier"),"key":req.q("key"),"host":req.q("host")}) } else { json!({"action":"search","query":req.q("q"),"tier":req.q("tier"),"limit":req.q("limit").parse::<i64>().unwrap_or(10)}) }), 400),
        ("POST", ["api", "memory"]) => ok_or(ops::memory(hive, &b), 400),
        ("POST", ["api", "life", "sync"]) => {
            let kind = match s(&b["kind"]).as_str() { "life_pulse" => "life_pulse", _ => "calendar_sync" };
            if kind == "calendar_sync" {
                let existing = hive.db.get("select id from objects where kind='calendar_sync' order by updated desc limit 1", &[]).and_then(|r| r["id"].as_i64());
                let payload = json!({"kind": "calendar_sync", "scope": "apple", "status": "open", "title": "Apple Calendar & Reminders", "data": b["data"]});
                ok_or(match existing { Some(eid) => ops::update_object(hive, eid, &payload), None => ops::put_object(hive, &payload) }, 400)
            } else {
                let ev = s(&b["event"]);
                if ev.is_empty() { return Res::err(400, "Missing life_pulse event."); }
                let existing = hive.db.get("select id, data_json from objects where kind='life_pulse' order by updated desc limit 1", &[]);
                let mut events = existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).and_then(|v| v["events"].as_array().cloned()).unwrap_or_default();
                events.push(json!({"event": ev, "at": b["at"].as_i64().unwrap_or_else(now)}));
                if events.len() > 200 { let cut = events.len() - 200; events.drain(0..cut); }
                let payload = json!({"kind": "life_pulse", "scope": "local", "status": "open", "title": "Passive Sleep & Wake Pulse", "data": {"events": events}});
                ok_or(match existing.and_then(|r| r["id"].as_i64()) { Some(eid) => ops::update_object(hive, eid, &payload), None => ops::put_object(hive, &payload) }, 400)
            }
        }
        ("POST", ["api", "life", "act"]) => {
            let nid = b["id"].as_i64().unwrap_or(0);
            let mode = s(&b["mode"]);
            let Some(row) = hive.db.get("select * from objects where id=? and kind='nudge'", args!(nid)) else { return Res::err(404, "No such nudge."); };
            if mode == "dismiss" || mode == "done" {
                return ok_or(ops::update_object(hive, nid, &json!({"status": if mode == "dismiss" { "dismissed" } else { "done" }})), 400);
            }
            let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
            let act = s(&data["action"]);
            let mut result = json!({"ok": true, "action": act});
            match act.as_str() {
                "focus_rule" => {
                    let site = s(&data["site"]).trim().trim_start_matches("site:").to_string();
                    if site.is_empty() { return Res::err(400, "focus_rule nudge needs site."); }
                    let secs = data["pause_seconds"].as_i64().unwrap_or(10).clamp(3, 30);
                    let (css, js) = focus_page_code(&site, secs);
                    let rtext = format!("Focus mode on {site}: strip infinite feed/reels + {secs}s breath pause");
                    match ops::add_rule(hive, &rtext, &s(&row["title"]), &format!("site:{site}")) {
                        Ok(rid) => { let _ = ops::set_page_code(hive, rid, &css, &js); result["rule_id"] = json!(rid); }
                        Err(e) => return Res::err(400, &e),
                    }
                }
                "task" => {
                    let txt = { let t = s(&data["prompt"]); if t.is_empty() { s(&row["title"]) } else { t } };
                    let req_id = hive.owner_request(&s(&b["node"]), &txt, &json!({}));
                    result["request_id"] = json!(req_id);
                }
                "collapse_notes" => {
                    let merged = s(&data["merged_text"]);
                    let ids: Vec<i64> = data["note_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                    if merged.trim().is_empty() || ids.is_empty() { return Res::err(400, "collapse_notes needs merged_text and note_ids."); }
                    let title = merged.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Merged note").chars().take(240).collect::<String>();
                    if let Ok(created) = ops::put_object(hive, &json!({"kind": "note", "scope": "", "status": "open", "title": title, "data": {"text": merged, "merged_from": ids}})) {
                        result["note_id"] = created["id"].clone();
                        for old_id in ids { let _ = ops::update_object(hive, old_id, &json!({"status": "done"})); }
                    }
                }
                "calendar_block" | "reminder" => {
                    let apple_act = if act == "calendar_block" { "add_event" } else { "add_reminder" };
                    let title = { let t = s(&data["title"]); if t.is_empty() { s(&row["title"]) } else { t } };
                    let mut a_args = json!({"action": apple_act, "title": title, "notes": s(&data["why"])});
                    if act == "calendar_block" {
                        if !s(&data["start"]).is_empty() { a_args["start"] = json!(s(&data["start"])); }
                        if !s(&data["end"]).is_empty() { a_args["end"] = json!(s(&data["end"])); }
                    } else if !s(&data["due"]).is_empty() {
                        a_args["due"] = json!(s(&data["due"]));
                    }
                    match hive.call_device_tool("mac_apple", &a_args, "life-nudge") {
                        Ok((txt, _)) => { result["apple"] = json!(txt); }
                        Err(e) => {
                            let _ = ops::put_object(hive, &json!({"kind": "calendar_pending", "scope": "", "status": "open", "title": title, "data": a_args}));
                            result["queued_for_mac"] = json!(true);
                            result["note"] = json!(e);
                        }
                    }
                }
                _ => {}
            }
            let _ = ops::update_object(hive, nid, &json!({"status": "done"}));
            Res::json(&result)
        }
        ("GET", ["api", "objects"]) => Res::json(&json!({"objects": ops::list_objects(hive, req.q("kind"), req.q("scope"), req.q("status"), req.q("q"), req.q("limit").parse::<i64>().unwrap_or(80)), "kinds": ops::object_kinds_summary(hive)})),
        ("POST", ["api", "objects"]) => ok_or(ops::put_object(hive, &b), 400),
        ("GET", ["api", "objects", _]) => match hive.db.get("select * from objects where id=?", args!(id(2))) {
            Some(r) => Res::json(&r),
            None => Res::err(404, "No such object."),
        },
        ("GET", ["api", "objects", _, "view"]) => match hive.db.get("select view_html from objects where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() => Res::new(200, "text/html; charset=utf-8", s(&r["view_html"]))
                .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:"),
            _ => Res::err(404, "No HTML view for this object."),
        },
        ("PATCH" | "PUT", ["api", "objects", _]) => ok_or(ops::update_object(hive, id(2), &b), 400),
        ("DELETE", ["api", "objects", _]) => ok_or(ops::delete_object(hive, id(2)).map(|()| json!({"ok":true})), 404),
        ("GET", ["api", "feedback"]) => Res::json(&json!(ops::list_objects(hive, "feedback", "", req.q("status"), req.q("q"), 100))),
        ("POST", ["api", "feedback"]) => ok_or(ops::report_feedback(hive, &s(&b["category"]), &s(&b["summary"]), &s(&b["detail"]), &s(&b["component"])), 400),
        ("GET", ["api", "accounts"]) => Res::json(&crate::setup::accounts_status(&hive.state)),
        ("POST", ["api", "accounts", "default"]) => ok_or(crate::setup::set_default_account(&hive.state, &s(&b["provider"])), 400),
        ("POST", ["api", "accounts", "login"]) => ok_or(crate::setup::start_account_login(&hive.state, &s(&b["provider"])), 400),
        ("POST", ["api", "accounts", "code"]) => ok_or(crate::setup::submit_account_code(&hive.state, &s(&b["provider"]), &s(&b["code"])), 400),
        ("GET", ["api", "files"]) => Res::json(&json!(hive.db.all("select * from files order by id desc limit 500", &[]))),
        ("POST", ["api", "files"]) => {
            // JSON/base64 also works over the browser extension's string-only P2P transport.
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Res::err(400, "Invalid attachment data") }
            } else { req.body.clone() };
            if data.len() > 25 * 1024 * 1024 { return Res::err(413, "Attachments must be 25 MB or smaller"); }
            let path = hive.save_file(if req.q("name").is_empty() { "upload" } else { req.q("name") }, &data, if req.q("node").is_empty() { "dashboard" } else { req.q("node") });
            if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(data.len() as u64) { return Res::err(500, "Couldn't save attachment"); }
            Res::json(&json!({"path":path.to_string_lossy()}))
        },
        ("GET", ["api", "files", .., fid]) => match hive.db.get("select * from files where id=?", args!(fid.parse::<i64>().unwrap_or(0))) {
            Some(f) => file_res(&req, &hive.state.join("files").join(format!("{fid}-{}", s(&f["name"]))), &s(&f["name"])).unwrap_or_else(|_| Res::err(404, "file gone")),
            None => Res::err(404, "no such file"),
        },
        ("GET", ["api", "tools"]) => Res::json(&json!([json!({"node":"orchestrator (agent)","tools":crate::tools::orchestrator()}), json!({"node":"worker (cloud)","tools":crate::tools::worker(&["vm".into(),"browser".into(),"hive".into()])})].into_iter().chain(hive.db.all("select id,kind,coalesce(display_name,name) as name,tools from nodes order by kind", &[]).into_iter().map(|n| json!({"node":format!("{} ({})", s(&n["kind"]), s(&n["name"])),"tools":serde_json::from_str::<Value>(&s(&n["tools"])).unwrap_or(json!([]))}))).collect::<Vec<_>>())),
        ("GET", ["api", "vm", "screen"]) => match crate::vm::screen() { Some(png) => Res::new(200, "image/png", png), None => Res::err(404, "VM screen not running.") },
        ("POST", ["api", "node", "hello"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = s(&b["id"]);
            hive.db.run("delete from nodes where kind=? and name=? and id!=? and display_name is null and seen < ?", args!(s(&b["kind"]), s(&b["name"]), nid.clone(), now() - 3_600_000));
            hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values(?,?,?,?,?,?,?) on conflict(id) do update set kind=excluded.kind,name=excluded.name,notes=excluded.notes,tools=excluded.tools,seen=excluded.seen,version=excluded.version",
                args!(nid, s(&b["kind"]), s(&b["name"]), s(&b["notes"]), b["tools"].clone(), now(), s(&b["version"])));
            let (th, label) = (hash(&token(&req)), format!("{}:{}", s(&b["kind"]), s(&b["name"])));
            if hive.db.get("select 1 from tokens where hash=? and node=?", args!(th.clone(), label)).is_some() {
                hive.db.run("update tokens set node_id='' where node_id=? and hash!=?", args!(nid.clone(), th.clone()));
                hive.db.run("update tokens set node_id=? where hash=?", args!(nid, th));
            }
            let (direct_addrs, direct_tls) = crate::p2p::direct_hints();
            let p2p_info = crate::p2p::endpoint_id(&hive.state).map(|id| json!({"id": id, "direct_addrs": direct_addrs, "direct_tls": direct_tls}));
            hive.bump(); Res::json(&json!({"ok":true,"version":hive_protocol::DEVICES,"p2p":p2p_info}))
        }
        ("GET", ["api", "node", "next"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = req.q("id").to_string();
            hive.db.run("update nodes set seen=? where id=?", args!(now(), nid));
            let call = hive.wait_until(25_000, || {
                if hive.moved_to.lock().unwrap().is_some() { return Some(json!({"_moved":true})); }
                let c = hive.db.get("select c.id,c.tool,c.args,t.id as task,t.title from calls c left join agents a on a.id=c.agent_id left join tasks t on t.id=a.task_id where c.node=? and c.status='queued' order by c.id limit 1", args!(nid))?;
                hive.db.run("update calls set status='sent' where id=?", args!(c["id"].clone())); Some(c)
            });
            if call.as_ref().is_some_and(|c| c["_moved"] == true) { return Res::new(410, "application/json", json!({"error":"Moved","moved_to":hive.moved_to.lock().unwrap().clone().unwrap_or_else(|| "auto".into())}).to_string()); }
            hive.db.run("update nodes set seen=? where id=?", args!(now(), nid));
            match call {
                Some(c) => {
                    let (mut a, tool) = (serde_json::from_str::<Value>(&s(&c["args"])).unwrap_or(json!({})), s(&c["tool"]));
                    if tool.ends_with("_take_over") { a["task"] = json!({"id":c["task"],"title":c["title"]}); }
                    if matches!(tool.as_str(), "browser_type_password" | "mac_type_password" | "windows_type_password") {
                        let auth = hive.db.get("select 1 from tokens where node_id=? and hash=?", args!(nid, hash(&token(&req)))).is_some();
                        let sec = if !auth { Err("Device token not bound to node.".into()) } else if s(&a["kind"]) == "card" { crate::cred::pick_card(&s(&a["site"]), &s(&a["field"])) }
                            else { crate::cred::pick(&s(&a["site"]), &s(&a["username"])).and_then(|l| l["password"].as_str().map(String::from).ok_or_else(|| "No saved password".into())) };
                        match sec { Ok(v) => a["password"] = json!(v), Err(e) => a["credential_error"] = json!(e) }
                    }
                    Res::json(&json!({"id":c["id"],"tool":c["tool"],"args":a}))
                }
                None => Res::new(204, "application/json", ""),
            }
        }
        ("POST", ["api", "node", "result"]) => { hive.db.run("update calls set status='done', result=? where id=?", args!(b["result"].to_string(), b["id"].as_i64().unwrap_or(0))); hive.bump(); Res::json(&json!({"ok":true})) }
        ("GET", ["api", "inbox"]) => {
            let tid = id_q(&req, "task");
            let aid = if tid > 0 {
                hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0)
            } else {
                hive.db.get("select id from agents where kind='claude' and name in (?1,'claude:'||?1,'codex:'||?1,'antigravity:'||?1,'cursor:'||?1,'gemini:'||?1) order by id desc limit 1", args!(req.q("session"))).and_then(|r| r["id"].as_i64()).unwrap_or(0)
            };
            let wait_secs = req.q("wait").parse::<u64>().unwrap_or(0).min(30);
            if aid > 0 && wait_secs == 0 {
                if req.q("idle") == "1" { hive.external_idle(aid); } else { hive.external_check_in(aid); }
            }
            let fetch_unread = || {
                let r = hive.db.all("select id,to_agent as agent_id,to_task as task_id,text,at,seen from messages where to_agent=? and kind='inbox' and seen=0 order by id", args!(aid));
                if r.is_empty() { None } else { Some(r) }
            };
            let rows = if aid > 0 && wait_secs > 0 {
                hive.wait_until(wait_secs * 1000, fetch_unread).unwrap_or_default()
            } else if aid > 0 {
                fetch_unread().unwrap_or_default()
            } else {
                Vec::new()
            };
            for r in &rows {
                if let Some(mid) = r["id"].as_i64() {
                    hive.db.run("update messages set seen=1 where id=?", args!(mid));
                }
            }
            Res::json(&json!({"messages":rows,"tasks":hive.db.all("select id,title,status from tasks where agent_id=? and status in ('working','needs')", args!(aid))}))
        }
        ("GET", ["api", "device", "tools"]) => Res::json(&hive.device_tools()),
        ("POST", ["api", "device", "call"]) => match hive.call_device_tool(&s(&b["tool"]), &b["args"], &s(&b["session"])) {
            Ok((text, images)) => Res::json(&json!({"ok": true, "text": text, "images": images})),
            Err(e) => Res::err(400, &e),
        },
        ("POST", ["api", "reinstall"]) => match ops::reinstall(hive, Actor::owner(), b["pull"].as_bool().unwrap_or(true)) {
            Ok(v) => Res::json(&json!({"ok": true, "text": v.message, "message": v.message, "commit": v.commit, "previous": v.previous, "changes": v.changes})),
            Err(e) => Res::err(500, &e),
        },
        _ => Res::err(404, "no such route"),
    }
}

fn focus_page_code(site: &str, secs: i64) -> (String, String) {
    let low = site.to_ascii_lowercase();
    let css = if low.contains("youtube") {
        "ytd-browse[page-subtype='home'] #contents, ytd-reel-shelf-renderer, a[title='Shorts'], #related { display:none !important; }".into()
    } else if low.contains("instagram") {
        "a[href*='/reels'], a[href*='/explore'], main section main { visibility:hidden !important; }".into()
    } else if low.contains("tiktok") {
        "[data-e2e='recommend-list-item-container'], [data-e2e='nav-foryou'] { display:none !important; }".into()
    } else if low.contains("x.com") || low.contains("twitter") {
        "[aria-label='Timeline: Your Home Timeline'], [data-testid='sidebarColumn'] { display:none !important; }".into()
    } else {
        String::new()
    };
    let js = format!(
        "(() => {{ if (sessionStorage.getItem('hive_focus_ok')) return; const d=document.createElement('div'); d.style='position:fixed;inset:0;z-index:2147483647;background:#14110f;color:#f6f1e6;display:grid;place-items:center;font:500 18px/1.5 -apple-system,sans-serif;text-align:center;padding:24px'; let n={secs}; const b=document.createElement('button'); b.disabled=true; b.style='margin-top:16px;padding:10px 18px;border-radius:99px;border:1px solid #48413a;background:#1c1916;color:#f6f1e6;font:600 14px -apple-system,sans-serif;cursor:pointer'; const t=document.createElement('div'); const wrap=document.createElement('div'); wrap.append(t,b); d.append(wrap); document.documentElement.append(d); const tick=()=>{{ t.textContent=n>0?`Take a breath (${{n}}s) — still want to open {site}?`:`Still want to open {site}?`; b.textContent=n>0?`Wait ${{n}}s`:'Continue intentionally'; b.disabled=n>0; if(n-->0) setTimeout(tick,1000); }}; b.onclick=()=>{{ sessionStorage.setItem('hive_focus_ok','1'); d.remove(); }}; tick(); }})();"
    );
    (css, js)
}

fn id_q(req: &Req, k: &str) -> i64 {
    req.q(k).parse().unwrap_or(0)
}
fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_hive(tag: &str, mem: bool) -> (Arc<Hive>, std::path::PathBuf) {
        let state = std::env::temp_dir().join(format!("hive-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&state).unwrap();
        let db = if mem {
            crate::db::Db::open(":memory:")
        } else {
            crate::db::Db::open(&state.join("hive.db").to_string_lossy())
        };
        let hive = Hive::new(
            db,
            state.clone(),
            None,
            crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
            "test".into(),
            "http://127.0.0.1:8790".into(),
        );
        (hive, state)
    }

    fn req(method: &str, path: &str, query: &[(&str, &str)], headers: &[(&str, &str)], body: &[u8], peer: &str) -> Req {
        Req {
            method: method.into(),
            path: path.into(),
            query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: body.to_vec(),
            peer: peer.into(),
        }
    }

    #[test]
    fn requested_worker_inputs_remain_available_alongside_task_context() {
        let (hive, state) = test_hive("requested-worker-inputs", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        hive.db.run("insert into requests(id,text) values(1,'Inspect attachment')", &[]);
        hive.db.run("insert into tasks(id,request_id,title,status) values(1,1,'Inspect','open')", &[]);
        hive.log(0, 0, 1, "owner via mac", "Inspect attachment");
        hive.log(0, 1, 1, "orchestrator", "Inspect the supplied file");
        hive.log(1, 1, 1, "session input", "Original full instructions");
        hive.log(1, 1, 1, "model input", "Original turn input");
        hive.log(1, 1, 1, "tool result", "Internal result");
        hive.log(2, 2, 2, "session input", "Other task instructions");
        let r = handle(
            &hive,
            req("GET", "/api/tasks/1", &[("session", "1")], &[("authorization", &auth)], &[], "127.0.0.1"),
        );
        assert_eq!(r.status, 200);
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        let rows = body["log"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["text"], "Inspect attachment");
        assert_eq!(rows[1]["who"], "orchestrator");
        assert_eq!(rows[2]["text"], "Original full instructions");
        assert_eq!(rows[3]["text"], "Original turn input");
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn folder_chat_survives_restart_with_pagination_and_incremental_updates() {
        let (hive, state) = test_hive("folder-chat", false);
        let folder = "/tmp/example project";
        for i in 1..=30 {
            let rid = hive.db.run("insert into requests(text,context) values(?,?)",
                args!(format!("Request {i}"), json!({"folder":folder})));
            hive.log(0, 0, rid, "owner via mac", &format!("Request {i}"));
            hive.log(0, 0, rid, "hive", &format!("Reply {i}"));
        }
        let other = hive.db.run("insert into requests(text,context) values(?,?)",
            args!("Other folder", json!({"folder":"/tmp/other"})));
        hive.log(0, 0, other, "owner via mac", "Other folder");
        drop(hive);
        let (hive, _) = test_hive("folder-chat", false);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let fetch = |query: &[(&str, &str)]| -> Vec<Value> {
            let r = handle(&hive, req("GET", "/api/orchestrator", query,
                &[("authorization", &auth)], &[], "127.0.0.1"));
            assert_eq!(r.status, 200);
            serde_json::from_slice(&r.body).unwrap()
        };
        let recent = fetch(&[("page", "recent"), ("folder", folder)]);
        assert_eq!(recent.len(), 25);
        assert_eq!(recent.last().unwrap()["text"], "Reply 30");
        let oldest = recent[0]["id"].to_string();
        let older = fetch(&[("page", "recent"), ("folder", folder), ("before", &oldest)]);
        assert_eq!(older.len(), 25);
        assert!(older.last().unwrap()["id"].as_i64() < recent[0]["id"].as_i64());
        let after = recent[recent.len() - 2]["id"].to_string();
        let incremental = fetch(&[("folder", folder), ("after", &after)]);
        assert_eq!(incremental.len(), 1);
        assert_eq!(incremental[0]["text"], "Reply 30");
        let all = fetch(&[]);
        assert_eq!(all.len(), 61);
        assert_eq!(all.last().unwrap()["text"], "Other folder");
        drop(hive);
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn attachments_roundtrip_binary_and_json_with_safe_names() {
        let (hive, state) = test_hive("attachments", true);
        let key = new_token(&hive, "test");
        let auth = format!("Bearer {key}");
        let bytes = b"\x00\xffpicture\n";
        for (body, ctype) in [
            (bytes.to_vec(), "application/octet-stream"),
            (json!({"data":hive_protocol::b64::encode(bytes)}).to_string().into_bytes(), "application/json"),
        ] {
            let r = handle(
                &hive,
                req(
                    "POST",
                    "/api/files",
                    &[("name", "../photo.png")],
                    &[("authorization", &auth), ("content-type", ctype)],
                    &body,
                    "127.0.0.1",
                ),
            );
            assert_eq!(r.status, 200);
            let value: Value = serde_json::from_slice(&r.body).unwrap();
            let path = std::path::PathBuf::from(value["path"].as_str().unwrap());
            assert_eq!(path.parent(), Some(state.join("files").as_path()));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        let bad = handle(
            &hive,
            req(
                "POST",
                "/api/files",
                &[],
                &[("authorization", &auth), ("content-type", "application/json")],
                br#"{"data":"%%%"}"#,
                "127.0.0.1",
            ),
        );
        assert_eq!(bad.status, 400);
        let denied = handle(&hive, req("POST", "/api/files", &[], &[], bytes, "192.0.2.1"));
        assert_eq!(denied.status, 401);
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn historical_planner_messages_are_not_owner_replies() {
        let (hive, state) = test_hive("authors", false);
        hive.db
            .run("insert into log(agent_id,task_id,request_id,who,text) values(1,515,123,'owner','Pause worker')", &[]);
        hive.db.run("insert into log(agent_id,task_id,request_id,who,text) values(1,515,0,'owner','Owner reply')", &[]);
        hive.db.run(
            "insert into log(agent_id,task_id,request_id,who,text) values(0,0,123,'owner via mac','Owner request')",
            &[],
        );
        drop(hive);
        let db = crate::db::Db::open(&state.join("hive.db").to_string_lossy());
        let rows = db.all("select who from log order by id", &[]);
        assert_eq!(rows[0]["who"], "orchestrator");
        assert_eq!(rows[1]["who"], "owner");
        assert_eq!(rows[2]["who"], "owner via mac");
        drop(db);
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn only_the_owners_own_devices_and_this_computer_sign_in() {
        let (hive, state) = test_hive("owners", true);
        let eid = "a".repeat(64);
        std::fs::write(state.join("p2p.json"), json!({"id": eid, "address": format!("iroh://{eid}")}).to_string()).unwrap();
        let ticket = crate::p2p::pair_ticket(&state, true).unwrap();
        let code = ticket["code"].as_str().unwrap().to_string();
        let body = br#"{"kind":"mac","name":"Mac"}"#;
        let with_code = json!({"kind":"android","name":"Pixel","code":code}).to_string().into_bytes();
        let bad_code = br#"{"kind":"android","name":"Pixel","code":"wrongcode123456"}"#;
        for path in ["/api/login", "/api/pair"] {
            for here in ["127.0.0.1:8790", "localhost:8790", "[::1]:8790"] {
                assert_eq!(handle(&hive, req("POST", path, &[], &[("host", here)], body, "127.0.0.1")).status, 200);
            }
            for bad in [
                req("POST", path, &[], &[("host", "127.0.0.1:8790"), ("x-forwarded-for", "100.64.0.3")], body, "127.0.0.1"),
                req("POST", path, &[], &[("host", "evil.example")], body, "127.0.0.1"),
                req("POST", path, &[], &[("host", "127.0.0.1:9999")], body, "127.0.0.1"),
                req("POST", path, &[], &[("host", "127.0.0.1:8790")], body, "iroh:bbbb"),
                req("POST", path, &[], &[("host", "hive")], bad_code, "iroh:bbbb"),
            ] {
                assert_eq!(handle(&hive, bad).status, 403);
            }
        }
        // Remote Iroh peer with valid owner pairing code succeeds and gets a valid bearer token.
        let paired = handle(&hive, req("POST", "/api/pair", &[], &[("host", "hive")], &with_code, "iroh:bbbb"));
        assert_eq!(paired.status, 200);
        let pv: Value = serde_json::from_slice(&paired.body).unwrap();
        let remote_tok = pv["token"].as_str().unwrap();
        assert!(valid(&hive, remote_tok));
        // Remote Iroh peer can exchange its paired token for a dashboard cookie via /api/login.
        let remote_login = handle(
            &hive,
            req("POST", "/api/login", &[], &[("host", "127.0.0.1:8791")], json!({"token":remote_tok}).to_string().as_bytes(), "iroh:bbbb"),
        );
        assert_eq!(remote_login.status, 200);
        assert!(remote_login.headers.iter().any(|(k, v)| k == "Set-Cookie" && v.starts_with("hive=")));
        // Local login sets valid cookie.
        let login = handle(&hive, req("POST", "/api/login", &[], &[("host", "127.0.0.1:8790")], body, "127.0.0.1"));
        let t = login
            .headers
            .iter()
            .find(|(k, _)| k == "Set-Cookie")
            .unwrap()
            .1
            .trim_start_matches("hive=")
            .split(';')
            .next()
            .unwrap()
            .to_string();
        assert!(valid(&hive, &t) && !valid(&hive, "nope") && !valid(&hive, ""));
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn unified_control_plane_routes_projects_inspect_grant_and_tools() {
        let (hive, state) = test_hive("ops-api", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let call = |m: &str, p: &str, q: &[(&str, &str)], b: Value| {
            let bytes = if b.is_null() { vec![] } else { b.to_string().into_bytes() };
            let r = handle(&hive, req(m, p, q, &[("authorization", &auth)], &bytes, "192.0.2.10"));
            (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
        };
        assert_eq!(
            call("POST", "/api/projects", &[], json!({"slug":"web","title":"Web App","summary":"Frontend"})).0,
            200
        );
        assert_eq!(call("GET", "/api/projects", &[], Value::Null).1[0]["slug"], "web");
        let tid = hive.add_task(0, &json!({"title":"UI","project":"web","nodes":["vm"]}));
        hive.db.run("insert into nodes(id,kind,name,tools,seen) values('b1','browser','Safari','[]',?)", args!(now()));
        assert_eq!(
            call("POST", &format!("/api/tasks/{tid}/grant"), &[], json!({"nodes":["browser"]})).1["nodes"],
            json!(["vm", "browser"])
        );
        assert_eq!(
            call("GET", "/api/inspect", &[("kind", "project"), ("name", "web")], Value::Null).1["project"]["title"],
            "Web App"
        );
        let tools = call("GET", "/api/tools", &[], Value::Null).1;
        let has = |node: &str, name: &str| {
            tools
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["node"] == node && g["tools"].as_array().unwrap().iter().any(|t| t["name"] == name))
        };
        assert!(has("orchestrator (agent)", "inspect") && has("worker (cloud)", "handoff"));
        assert_eq!(
            call("GET", "/api/instructions/worker", &[], Value::Null).1["text"],
            call("GET", "/api/instructions/agent", &[], Value::Null).1["text"]
        );
        let models = call("GET", "/api/models", &[], Value::Null).1;
        let accounts = call("GET", "/api/accounts", &[], Value::Null).1["accounts"].as_array().unwrap().clone();
        for a in &accounts {
            let id = a["id"].as_str().unwrap();
            let dm = a["default_model"].as_str().unwrap();
            let de = a["default_effort"].as_str().unwrap();
            assert!(!dm.is_empty() && !de.is_empty());
            assert!(models[id].as_array().unwrap().iter().any(|m| m.as_str() == Some(dm)));
        }
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn server_backup_requires_owner_or_auth_and_hello_returns_410_when_moved() {
        let (hive, state) = test_hive("migrate-api", false);
        let auth = format!("Bearer {}", new_token(&hive, "mac:Mac"));
        assert_eq!(handle(&hive, req("GET", "/api/server/backup", &[], &[], &[], "192.0.2.10")).status, 403);
        let bak = handle(&hive, req("GET", "/api/server/backup", &[], &[("authorization", &auth)], &[], "192.0.2.10"));
        assert!(
            bak.status == 200 && bak.ctype == "application/vnd.sqlite3" && bak.body.starts_with(b"SQLite format 3\0")
        );
        let moved_id = format!("iroh://{}", "b".repeat(64));
        *hive.moved_to.lock().unwrap() = Some(moved_id.clone());
        let moved = handle(
            &hive,
            req(
                "POST",
                "/api/node/hello",
                &[],
                &[("authorization", &auth)],
                br#"{"id":"m1","kind":"mac","name":"Mac","tools":[]}"#,
                "127.0.0.1",
            ),
        );
        assert_eq!(
            (moved.status, serde_json::from_slice::<Value>(&moved.body).unwrap()["moved_to"].clone()),
            (410, json!(moved_id))
        );
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn task_chats_keep_context_and_state_reports_planning_and_idle() {
        let (hive, state) = test_hive("task-chat-status", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let get = |path: &str, query: &[(&str, &str)]| -> Value {
            let r = handle(&hive, req("GET", path, query, &[("authorization", &auth)], &[], "127.0.0.1"));
            assert_eq!(r.status, 200);
            serde_json::from_slice(&r.body).unwrap()
        };
        hive.db.run("insert into requests(id,node,text,status) values(1,'mac','Fix chat','new')", &[]);
        hive.db.run("insert into tasks(id,request_id,title,status,agent_id) values(1,1,'Fix chat','working',1)", &[]);
        hive.db.run("insert into agents(id,task_id,kind,status) values(1,1,'codex','idle')", &[]);
        hive.log(0, 0, 1, "owner via mac", "Fix chat");
        hive.log(0, 1, 1, "hive", "New task #1: Fix chat");
        hive.log(1, 1, 0, "session input", "Original instructions");
        hive.log(0, 1, 0, "orchestrator", "Include original context");
        hive.log(0, 1, 0, "monitor", "Internal watchdog noise");
        hive.log(0, 2, 0, "hive", "Other task stays private");
        let chat = get("/api/tasks/1", &[]);
        let log = chat["log"].as_array().unwrap();
        assert_eq!(log.len(), 4);
        assert_eq!(log[0]["text"], "Fix chat");
        assert_eq!(log[2]["who"], "session input");
        assert_eq!(log[3]["who"], "orchestrator");
        let st = get("/api/state", &[]);
        assert_eq!(st["planning"], true);
        assert_eq!(st["planning_folders"], json!([""]));
        assert_eq!(st["tasks"][0]["status"], "idle");
        hive.db.run("update requests set status='planned' where id=1", &[]);
        hive.db.run("insert into requests(id,node,text,status) values(2,'worker:#1','Worker escalation','new')", &[]);
        hive.db.run("update agents set status='working' where id=1", &[]);
        let st2 = get("/api/state", &[]);
        assert_eq!(st2["planning"], false);
        assert_eq!(st2["planning_folders"], json!([]));
        assert_eq!(st2["tasks"][0]["status"], "working");
        let raw = r#"{"arguments":{"command":"unfinished"#;
        hive.log(1, 1, 0, "progress", "[working] Checked the folder");
        hive.log(1, 1, 0, "tool-item", raw);
        hive.db.run("update tasks set progress=? where id=1", args!(raw));
        let preview = &get("/api/state", &[])["tasks"][0];
        assert_eq!(preview["progress"], "");
        assert_eq!(preview["last_log"], "Checked the folder");
        assert_eq!(preview["last_log_who"], "progress");
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn external_session_requests_stay_out_of_orchestrator_chat_and_queue() {
        let (hive, state) = test_hive("external-session", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        ops::add_rule(&hive, "Keep vm under cloud/", "move vm", "folder:/repo/hive").unwrap();
        let body = json!({
            "text": "why did vm go back to root?",
            "node": "mac",
            "agent": "claude:sess-1",
            "context": {"folder": "/repo/hive", "session": "sess-1", "harness": "claude"}
        })
        .to_string()
        .into_bytes();
        let res = handle(
            &hive,
            req("POST", "/api/requests", &[("wait", "1")], &[("authorization", &auth)], &body, "127.0.0.1"),
        );
        assert_eq!(res.status, 200);
        let got: Value = serde_json::from_slice(&res.body).unwrap();
        let rid = got["id"].as_i64().unwrap();
        assert_eq!(got["status"], "external");
        assert!(got["rules"].as_array().unwrap().iter().any(|r| r["text"] == "Keep vm under cloud/"));
        assert!(!hive.is_planning());
        assert_eq!(hive.next_request_to_plan(), None);

        // Even legacy external logs already in the DB stay hidden from the orchestrator chat feed.
        hive.log(0, 0, rid, "owner via mac", "legacy leaked prompt");
        hive.log(0, 0, rid, "hive", "legacy leaked reply");
        for q in [&[("page", "recent"), ("folder", "/repo/hive")][..], &[("folder", "/repo/hive")][..]] {
            let r = handle(&hive, req("GET", "/api/orchestrator", q, &[("authorization", &auth)], &[], "127.0.0.1"));
            assert_eq!(r.status, 200);
            let rows: Vec<Value> = serde_json::from_slice(&r.body).unwrap();
            assert!(rows.is_empty(), "expected no external session rows in orchestrator chat: {rows:?}");
        }

        // External add_task still attaches to the external session and records the prompt in its own task chat.
        let tid = hive.add_task(rid, &json!({"title":"Move vm folder","quote":"why did vm go back to root?","nodes":["mac"]}));
        let tchat: Value = serde_json::from_slice(
            &handle(&hive, req("GET", &format!("/api/tasks/{tid}"), &[], &[("authorization", &auth)], &[], "127.0.0.1"))
                .body,
        )
        .unwrap();
        assert!(tchat["log"].as_array().unwrap().iter().any(|l| l["who"] == "owner" && l["text"] == "why did vm go back to root?"));

        // Explicit hand_off has empty agent and still queues normally for the orchestrator.
        let handoff = json!({
            "text": "External agent claude sends on the owner's behalf: check Safari\n\nContext: verified PR #25",
            "node": "mac",
            "context": {"folder": "/repo/hive", "external_agent": "claude:sess-1"}
        })
        .to_string()
        .into_bytes();
        let hres = handle(&hive, req("POST", "/api/requests", &[], &[("authorization", &auth)], &handoff, "127.0.0.1"));
        assert_eq!(hres.status, 200);
        let hrid = serde_json::from_slice::<Value>(&hres.body).unwrap()["id"].as_i64().unwrap();
        assert!(hive.is_planning());
        assert_eq!(hive.next_request_to_plan(), Some(hrid));
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn instructions_symlink_rules_direct_sessions_task_views_and_p2p_apps_work_end_to_end() {
        let (hive, state) = test_hive("specs-e2e", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let real_dir = state.join("omni_codec");
        std::fs::create_dir_all(&real_dir).unwrap();
        #[cfg(unix)]
        let link_dir = { let p = state.join("image_compression"); std::os::unix::fs::symlink(&real_dir, &p).unwrap(); p };
        #[cfg(not(unix))]
        let link_dir = real_dir.clone();

        // Rules scoped to symlink or project slug match both symlink and real directory.
        ops::add_rule(&hive, "Use A100 not L4", "never L4", &format!("folder:{}", link_dir.display())).unwrap();
        ops::add_rule(&hive, "Use 50% budget", "50% quota", "project:omni_codec").unwrap();
        let r_res = handle(
            &hive,
            req("GET", "/api/rules", &[("folder", &real_dir.to_string_lossy())], &[("authorization", &auth)], &[], "127.0.0.1"),
        );
        assert_eq!(r_res.status, 200);
        let rules: Vec<Value> = serde_json::from_slice(&r_res.body).unwrap();
        assert!(rules.iter().any(|r| r["text"] == "Use A100 not L4"));
        assert!(rules.iter().any(|r| r["text"] == "Use 50% budget"));

        // Direct session bypasses orchestrator planning and supports per-task HTML dashboard.
        let sbody = json!({"prompt":"Build neural codec","folder":real_dir.to_string_lossy(),"title":"Codec Direct"}).to_string().into_bytes();
        let sres = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], &sbody, "127.0.0.1"));
        assert_eq!(sres.status, 200);
        let sess: Value = serde_json::from_slice(&sres.body).unwrap();
        let tid = sess["id"].as_i64().unwrap();
        assert_eq!(sess["mode"], "direct");
        assert_eq!(hive.next_request_to_plan(), None);
        assert_eq!(handle(&hive, req("PUT", &format!("/api/tasks/{tid}/view"), &[], &[("authorization", &auth)], br#"{"html":"<h1>Live Status</h1>"}"#, "127.0.0.1")).status, 200);
        let view = handle(&hive, req("GET", &format!("/api/tasks/{tid}/view"), &[], &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(view.status, 200);
        assert!(String::from_utf8_lossy(&view.body).contains("<h1>Live Status</h1>"));

        // Dynamic P2P app, multiplayer state versioning, and portable .hive-addon.json export/import.
        let app_body = json!({"slug":"trivia-night","title":"Trivia","description":"Club game","html":"<h1>Trivia</h1>"}).to_string().into_bytes();
        assert_eq!(handle(&hive, req("POST", "/api/apps", &[], &[("authorization", &auth)], &app_body, "127.0.0.1")).status, 200);
        let served = handle(&hive, req("GET", "/app/trivia-night", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(served.status, 200);
        assert!(String::from_utf8_lossy(&served.body).contains("<h1>Trivia</h1>"));
        let st_res = handle(&hive, req("POST", "/api/apps/trivia-night/state", &[], &[("authorization", &auth)], br#"{"round":2,"score":{"p1":10}}"#, "127.0.0.1"));
        assert_eq!(st_res.status, 200);
        let st_v: Value = serde_json::from_slice(&st_res.body).unwrap();
        assert_eq!(st_v["version"], 2);
        assert_eq!(st_v["state"]["round"], 2);
        let exp = handle(&hive, req("GET", "/api/apps/trivia-night/export", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(exp.status, 200);
        let bundle: Value = serde_json::from_slice(&exp.body).unwrap();
        assert_eq!(bundle["format"], "hive-addon-v1");
        assert_eq!(handle(&hive, req("POST", "/api/apps/import", &[], &[("authorization", &auth)], &exp.body, "127.0.0.1")).status, 200);
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn live_views_carry_the_kit_keep_state_and_steer_the_agent_and_marketplace_interfaces_rank_and_hydrate() {
        let (hive, state) = test_hive("live-views", true);
        let token = new_token(&hive, "test");
        let auth = format!("Bearer {token}");
        let call = |m: &str, p: &str, extra: &[(&str, &str)], body: Value| {
            let bytes = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
            let headers = [&[("authorization", auth.as_str()), ("host", "127.0.0.1:8790")], extra].concat();
            handle(&hive, req(m, p, &[], &headers, &bytes, "127.0.0.1"))
        };
        let json = |r: &Res| serde_json::from_slice::<Value>(&r.body).unwrap();
        let text = |r: &Res| String::from_utf8_lossy(&r.body).to_string();
        let csp = |r: &Res| r.headers.iter().find(|h| h.0 == "Content-Security-Policy").map(|h| h.1.clone()).unwrap_or_default();
        let tid = hive.add_task(0, &json!({"title":"Cut the trip video"}));
        let (view, act, st) = (format!("/api/tasks/{tid}/view"), format!("/api/tasks/{tid}/action"), format!("/api/tasks/{tid}/state"));

        // A served task view: Design Kit and SDK first, told its task and saved state, and locked to Hive's files, font and this task's two endpoints.
        assert_eq!(call("PUT", &view, &[], json!({"html":"<video src=\"/api/files/7\"></video>","state":{"clips":[{"id":"a","start":0,"end":8}],"note":"</script>"}})).status, 200);
        let served = call("GET", &view, &[], Value::Null);
        let page = text(&served);
        assert!(page.starts_with("<!doctype html><style id=\"hive-kit\">") && page.contains("<script id=\"hive-sdk\">") && page.contains("window.hive = {"), "kit and SDK lead the page");
        assert!(page.contains(&format!("\"task\":{tid}")) && page.contains("\"clips\":[{") && page.contains("\\u003c/script>") && !page.contains("\"note\":\"</script>"), "state rides in the SDK without breaking out of it");
        let pass = file_key(&hash(&token));
        assert!(page.contains(&format!("<video src=\"/api/files/{pass}/7\">")) && !page.contains(&token), "media links carry the file pass, never the token");
        let policy = csp(&served);
        assert!(policy.starts_with("default-src 'none';") && policy.contains("media-src blob: 127.0.0.1:8790/api/files/;") && policy.contains("img-src data: blob: 127.0.0.1:8790/api/files/;"), "got: {policy}");
        assert!(policy.contains(&format!("connect-src 127.0.0.1:8790/api/tasks/{tid}/action 127.0.0.1:8790/api/tasks/{tid}/state;")) && policy.ends_with("form-action 'none'") && !policy.contains("http"), "got: {policy}");

        // The file pass opens stored files (ranges included, for video) and nothing else; a link with the key trades it for the cookie.
        let path = hive.save_file("clip.mp4", b"0123456789", "test");
        let fid = path.file_name().unwrap().to_string_lossy().split('-').next().unwrap().to_string();
        let anon = |p: &str, headers: &[(&str, &str)]| handle(&hive, req("GET", p, &[], headers, &[], "127.0.0.1"));
        let part = anon(&format!("/api/files/{pass}/{fid}"), &[("range", "bytes=2-5")]);
        assert_eq!((part.status, part.ctype.as_str(), part.body.as_slice()), (206, "video/mp4", &b"2345"[..]));
        assert!(part.headers.contains(&("Content-Range".into(), "bytes 2-5/10".into())));
        assert_eq!(anon(&format!("/api/files/{pass}/{fid}"), &[("range", "bytes=-3")]).body, b"789");
        assert_eq!(anon(&format!("/api/files/{fid}"), &[]).status, 401);
        assert_eq!(anon(&format!("/api/files/wrong/{fid}"), &[]).status, 401);
        assert_eq!(anon(&format!("/api/tasks/{pass}/view"), &[]).status, 401);
        let traded = handle(&hive, req("GET", &view, &[("key", &token)], &[], &[], "127.0.0.1"));
        assert_eq!(traded.status, 302);
        assert!(traded.headers.contains(&("Location".into(), view.clone())) && traded.headers.iter().any(|h| h.0 == "Set-Cookie" && h.1.contains("HttpOnly")));

        // State is patched quietly; an action saves its state patch and reaches the agent with the exact values.
        assert_eq!(json(&call("POST", &st, &[], json!({"crop":"9:16","note":null})))["state"], json!({"clips":[{"id":"a","start":0,"end":8}],"crop":"9:16"}));
        let steers = || hive.db.all("select text from log where task_id=? and who='owner' order by id", args!(tid)).iter().map(|r| s(&r["text"])).collect::<Vec<_>>();
        assert!(steers().is_empty(), "saving state alone never messages the agent");
        let acted = call("POST", &act, &[], json!({"kind":"edit","engine":"ffmpeg","changes":[{"kind":"trim","clip":"a","start":1.5,"end":6}],"state":{"clips":[{"id":"a","start":1.5,"end":6}]}}));
        assert_eq!(json(&acted)["state"]["clips"][0]["start"], 1.5);
        assert_eq!(json(&call("GET", &st, &[], Value::Null))["state"]["crop"], "9:16");
        let steer = steers().pop().unwrap();
        assert!(steer.starts_with("The owner used a control in this task's live view. Do exactly this") && steer.contains(r#"Action: {"changes":[{"clip":"a","end":6,"kind":"trim","start":1.5}],"engine":"ffmpeg","kind":"edit"}"#) && steer.contains(r#"View state: {"clips":[{"end":6,"id":"a","start":1.5}],"crop":"9:16"}"#), "got: {steer}");
        assert_eq!(call("POST", &act, &[], json!({"kind":"point","selector":"#timeline > article:nth-of-type(2)","text":"Beach","rect":{"x":1,"y":2,"w":3,"h":4},"prompt":"trim 0.5s off this clip"})).status, 200);
        let pointed = steers().pop().unwrap();
        assert!(pointed.starts_with("The owner pointed at `#timeline > article:nth-of-type(2)` in this task's live view and said: \"trim 0.5s off this clip\"."), "got: {pointed}");
        assert_eq!(call("POST", "/api/tasks/99999/action", &[], json!({"kind":"x"})).status, 409);

        // Marketplace: name, tag and engine matches outrank a mention in the description, votes order the rest, and metadata defaults are filled in.
        let ranked = ops::rank_addons(vec![
            json!({"slug":"notes","description":"Keep notes on a video","votes":900}),
            json!({"slug":"clip-lite","tags":["video"],"votes":3}),
            json!({"slug":"studio","oss_engines":["ffmpeg"],"category":"video","kind":"interface","votes":40}),
            json!({"slug":"weather","votes":5000}),
        ], "video");
        assert_eq!(ranked.iter().map(|a| s(&a["slug"])).collect::<Vec<_>>(), ["studio", "clip-lite", "notes"]);
        assert_eq!((&ranked[0]["kind"], &ranked[1]["kind"], &ranked[1]["tweakable"]), (&json!("interface"), &json!("addon"), &json!(true)));
        assert_eq!(s(&ops::rank_addons(vec![json!({"slug":"a","votes":1}), json!({"slug":"b","votes":7})], "")[0]["slug"]), "b");

        // Interfaces install with SHA-256 hash verification, hydrate onto a task in one step with task state, and export with metadata.
        for (slug, title, html, engines) in [
            ("video-clip-studio", "Video Clip Studio", "<title>Video Clip Studio</title><main id=studio></main>", json!(["ffmpeg"])),
            ("disk-space-cleaner", "Disk Space Cleaner", "<title>Disk Space Cleaner</title><main id=disk></main>", json!(["du"])),
            ("compare-decide", "Compare & Decide", "<title>Compare & Decide</title><main id=cmp></main>", json!([])),
        ] {
            let app = json!({"slug":slug,"title":title,"description":"Test","kind":"interface","author":"Hive","tweakable":true,"oss_engines":engines,"html":html});
            assert_eq!(call("POST", "/api/apps/import", &[], json!({"sha256":hash(html),"app":app})).status, 200);
        }
        let installed = json(&call("GET", "/api/apps", &[], Value::Null));
        assert!(installed.as_array().unwrap().iter().all(|a| a["kind"] == "interface" && a["tweakable"] == true && a["author"] == "Hive" && a.get("meta").is_none()));
        assert!(hive.tool_inner("ui", &json!({"action":"use_interface","slug":"not-installed"}), 2, tid).unwrap_err().contains("isn't installed"));
        let clips = json!({"clips":[{"id":"b","name":"Beach","file":7,"duration":9,"start":0,"end":9}]});
        assert!(hive.tool_inner("ui", &json!({"action":"use_interface","slug":"video-clip-studio","state":clips}), 2, tid).unwrap().as_str().unwrap().contains("window.hive.action"));
        let studio = text(&call("GET", &view, &[], Value::Null));
        assert!(studio.contains("<title>Video Clip Studio</title>") && studio.contains("\"name\":\"Beach\"") && !studio.contains("\"crop\":\"9:16\""), "the interface shows this task's state, replacing the old one");
        assert_eq!(call("POST", &format!("/api/tasks/{tid}/use_interface"), &[], json!({"slug":"compare-decide"})).status, 200);
        assert_eq!(json(&call("GET", &st, &[], Value::Null))["state"], clips, "hydrating without state keeps what the task had");
        assert_eq!(json(&call("GET", "/api/state", &[], Value::Null))["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid).unwrap()["view_rev"], 3);
        hive.tool_inner("ui", &json!({"action":"publish_app","slug":"compare-decide","html":"<h1>mine</h1>","tags":["mine"]}), 2, tid).unwrap();
        let bundle = json(&call("GET", "/api/apps/compare-decide/export", &[], Value::Null));
        assert_eq!((&bundle["app"]["kind"], &bundle["app"]["tags"], &bundle["app"]["author"]), (&json!("interface"), &json!(["mine"]), &json!("Hive")), "a re-publish keeps the metadata it doesn't restate");

        // "Tweak with Agent" opens a session whose live view is the interface itself.
        let tweak = json(&call("POST", "/api/apps/video-clip-studio/tweak", &[], Value::Null));
        assert_eq!((s(&tweak["title"]).as_str(), s(&tweak["mode"]).as_str()), ("Tweak Video Clip Studio", "direct"));
        assert!(text(&call("GET", &format!("/api/tasks/{}/view", tweak["id"]), &[], Value::Null)).contains("<title>Video Clip Studio</title>"));
        assert_eq!(call("POST", "/api/apps/nope/tweak", &[], Value::Null).status, 404);

        // A mini-app opened on its own gets the same kit; with no task to steer, its actions become requests for the orchestrator.
        let app = call("GET", "/app/disk-space-cleaner", &[], Value::Null);
        assert!(text(&app).contains("<script id=\"hive-sdk\">") && text(&app).contains("\"app\":\"disk-space-cleaner\""));
        let asked = json(&call("POST", "/api/apps/disk-space-cleaner/action", &[], json!({"kind":"clean","paths":["~/Library/Caches"],"state":{"selected":["~/Library/Caches"]}})));
        let request = hive.db.get("select text, node from requests where id=?", args!(asked["id"].clone())).unwrap();
        assert!(s(&request["text"]).contains("the \"disk-space-cleaner\" app") && s(&request["text"]).contains(r#""paths":["~/Library/Caches"]"#) && s(&request["node"]) == "disk-space-cleaner app");
        assert_eq!(json(&call("GET", "/api/apps/disk-space-cleaner/state", &[], Value::Null))["state"]["selected"][0], "~/Library/Caches");
        assert!(call("GET", "/inter.woff2", &[], Value::Null).headers.contains(&("Access-Control-Allow-Origin".into(), "*".into())));
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn approval_guidance_reaches_only_the_requesting_session() {
        let (hive, state) = test_hive("approval-guidance", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let task = |name: &str| hive.add_task(0, &json!({"title":"Publish","mode":"external","agent":name}));
        let (first, second) = (task("codex:first"), task("codex:second"));
        let request = |task| ops::create_approval(&hive, task, 0, "mac_shell", "destructive_shell", "Force-push Git changes", "same", "hash", "", "");
        let a = request(first);
        assert_ne!(a["id"], request(second)["id"]);
        let path = format!("/api/approvals/{}/decide", s(&a["id"]));
        let post = |body: &[u8]| handle(&hive, req("POST", &path, &[], &[("authorization", &auth)], body, "127.0.0.1"));
        assert_eq!(post(br#"{"action":"unknown"}"#).status, 400);
        assert_eq!(post(br#"{"comment":"Check with me first"}"#).status, 200);
        assert_eq!(ops::list_approvals(&hive, "pending").len(), 2);
        let denied = post(br#"{"action":"deny","comment":"Use a branch"}"#);
        assert_eq!(serde_json::from_slice::<Value>(&denied.body).unwrap()["status"], "denied");
        let inbox = hive.db.all("select to_task,text from messages where kind='inbox' order by id", &[]);
        assert_eq!(inbox.len(), 2);
        assert!(inbox.iter().all(|m| m["to_task"] == first));
        assert!(s(&inbox[1]["text"]).contains("Use a branch"));
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn blocks_dns_rebinding_csrf_and_serves_approvals_and_receipts() {
        let (hive, state) = test_hive("sec-approvals", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        // DNS rebinding and external web Origin must be rejected with 403 on both local and Iroh proxy.
        assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("host", "evil.attacker.com:8791")], &[], "127.0.0.1")).status, 403);
        assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("origin", "https://evil.attacker.com")], &[], "iroh:aaaa")).status, 403);
        assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("host", "127.0.0.1:8791"), ("origin", "http://127.0.0.1:8791")], &[], "iroh:aaaa")).status, 200);
        assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("origin", "safari-web-extension://hive")], &[], "127.0.0.1")).status, 200);

        // Approvals API + deterministic task receipt.
        let tid = hive.db.run("insert into tasks(request_id,title,quote,status,at,updated) values(0,'Deploy','deploy','working',1000,6000)", &[]);
        let apr = ops::create_approval(&hive, tid, 1, "human_rescue", "rescue", "Touch ID needed on chase.com", "Safari|https://chase.com", "h1", "Safari", "https://chase.com");
        let aid = apr["id"].as_str().unwrap().to_string();
        let list: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/approvals", &[("status", "pending")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["target_url"], "https://chase.com");
        assert_eq!(list[0]["task_title"], "Deploy");
        assert_eq!(list[0]["detail"], "Safari|https://chase.com");
        let td: Value = serde_json::from_slice(&handle(&hive, req("GET", &format!("/api/tasks/{tid}"), &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert_eq!(td["receipt"]["elapsed_sec"], 5);
        let decide = |body: &[u8]| handle(&hive, req("POST", &format!("/api/approvals/{aid}/decide"), &[], &[("authorization", &auth)], body, "127.0.0.1"));
        assert_eq!(decide(br#"{"action":"comment","comment":" "}"#).status, 400);
        assert_eq!(decide(br#"{"action":"comment","comment":"Wait for me"}"#).status, 200);
        assert_eq!(ops::list_approvals(&hive, "pending").len(), 1);
        assert!(hive.db.get("select id from log where task_id=? and who='owner' and text='Wait for me'", args!(tid)).is_some());
        let dec = decide(br#"{"approved":true}"#);
        assert_eq!(dec.status, 200);
        assert_eq!(serde_json::from_slice::<Value>(&dec.body).unwrap()["status"], "approved");
        // Add-on marketplace search + SHA-256 tamper rejection + One-Way Door gate on install_addon.
        let bad_addon = json!({"format":"hive-addon-v1","sha256":"0000","app":{"slug":"bad","title":"Bad","description":"","html":"<h1>x</h1>"}}).to_string().into_bytes();
        assert_eq!(handle(&hive, req("POST", "/api/apps/import", &[], &[("authorization", &auth)], &bad_addon, "127.0.0.1")).status, 400);
        let inst_err = hive.tool_inner("ui", &json!({"action":"install_addon","slug":"parakeet-voice"}), 2, 0).unwrap_err();
        assert!(inst_err.contains("Blocked one-way door"), "install_addon must require owner approval, got: {inst_err}");
        // Generalized structured objects (custom kinds, FTS5 search, HTML view, secret rejection) + privacy-scrubbed feedback + /api/state historical done-task cap.
        let o1 = handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"job_application","scope":"project:career","title":"Anthropic SWE","data":{"company":"Anthropic","stage":"interview"},"view_html":"<h2>Anthropic SWE</h2>"}).to_string().into_bytes(), "127.0.0.1"));
        assert_eq!(o1.status, 200);
        let oid = serde_json::from_slice::<Value>(&o1.body).unwrap()["id"].as_i64().unwrap();
        let osearch: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/objects", &[("kind", "job_application"), ("q", "Anthropic")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert_eq!(osearch["objects"].as_array().unwrap().len(), 1);
        assert_eq!(osearch["objects"][0]["data"]["stage"], "interview");
        let oview = handle(&hive, req("GET", &format!("/api/objects/{oid}/view"), &[], &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(oview.status, 200);
        assert!(String::from_utf8_lossy(&oview.body).contains("Anthropic SWE"));
        assert_eq!(handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"note","title":"secret","data":{"key":"sk-1234567890abcdefghij"}}).to_string().into_bytes(), "127.0.0.1")).status, 400);
        assert_eq!(handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"instruction_ledger","title":"Task #1","data":{}}).to_string().into_bytes(), "127.0.0.1")).status, 400);
        // Passive life pulse + Apple calendar sync + 1-tap focus_rule & collapse_notes nudges.
        assert_eq!(handle(&hive, req("POST", "/api/life/sync", &[], &[("authorization", &auth)], &json!({"kind":"life_pulse","event":"wake","at":1000}).to_string().into_bytes(), "127.0.0.1")).status, 200);
        assert_eq!(handle(&hive, req("POST", "/api/life/sync", &[], &[("authorization", &auth)], &json!({"kind":"calendar_sync","data":{"events":[{"title":"Standup"}]}}).to_string().into_bytes(), "127.0.0.1")).status, 200);
        let nd = handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"nudge","title":"Strip Instagram Reels + 10s pause","data":{"why":"CHI 2022 + PNAS 2023","action":"focus_rule","site":"instagram.com","pause_seconds":10}}).to_string().into_bytes(), "127.0.0.1"));
        let nd_id = serde_json::from_slice::<Value>(&nd.body).unwrap()["id"].as_i64().unwrap();
        let acted: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/life/act", &[], &[("authorization", &auth)], &json!({"id":nd_id,"mode":"do"}).to_string().into_bytes(), "127.0.0.1")).body).unwrap();
        assert!(acted["rule_id"].as_i64().unwrap_or(0) > 0, "focus_rule nudge must install a real site page_code rule");
        let fb = handle(&hive, req("POST", "/api/feedback", &[], &[("authorization", &auth)], &json!({"category":"bug","component":"hooks","summary":"Failed in /Users/you/repo for dev@example.com with sk-1234567890abcdefghij"}).to_string().into_bytes(), "127.0.0.1"));
        assert_eq!(fb.status, 200);
        let fbt = serde_json::from_slice::<Value>(&fb.body).unwrap()["title"].as_str().unwrap().to_string();
        assert!(!fbt.contains("/Users/you") && !fbt.contains("dev@example.com") && !fbt.contains("sk-1234") && fbt.contains("~/repo") && fbt.contains("[redacted-email]"));
        for i in 0..55 {
            hive.db.run("insert into tasks(request_id,title,quote,status,at,updated) values(0,?,?, 'done', ?, ?)", args!(format!("Old {i}"), "q", i, i));
        }
        let st_cap: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        let done_n = st_cap["tasks"].as_array().unwrap().iter().filter(|t| t["status"] == "done").count();
        assert_eq!(done_n, 40, "/api/state must cap historical done tasks to 40");
        assert!(st_cap["object_kinds"].as_array().unwrap().iter().any(|k| k["kind"] == "job_application"));
        // Pointed screen-context requests match both site: (extracted from context.url) and app: rules.
        let _ = ops::add_rule(&hive, "Summarize calendar changes concisely", "q", "app:Calendar");
        let _ = ops::add_rule(&hive, "Cite row numbers for Google Sheets", "q", "site:docs.google.com");
        let pointed = json!({"text":"What changed here?","node":"mac","agent":"pointer-test","context":{"pointed":true,"app":"Calendar","url":"https://docs.google.com/spreadsheets/d/123","screen_context":{"preview":"Launch review"}}});
        let pres: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/requests", &[], &[("authorization", &auth)], &pointed.to_string().into_bytes(), "127.0.0.1")).body).unwrap();
        let prules = pres["rules"].as_array().unwrap();
        assert!(prules.iter().any(|r| r["scope"] == "app:Calendar") && prules.iter().any(|r| r["scope"] == "site:docs.google.com"), "pointed request must match app: and site: rules from context.url, got: {prules:?}");
        // Legacy /api/instructions CRUD routes are removed; active agent batch POST /api/tasks creates multiple session-isolated tasks that track cleanly until all finish.
        assert_eq!(handle(&hive, req("GET", "/api/instructions", &[], &[("authorization", &auth)], &[], "127.0.0.1")).status, 404);
        assert_eq!(handle(&hive, req("POST", "/api/instructions", &[], &[("authorization", &auth)], br#"{"text":"legacy"}"#, "127.0.0.1")).status, 404);
        let batch = json!({"agent":"antigravity:sess-a","project":"proj","mode":"external","nodes":["mac"],"tasks":[{"title":"Unify tasks and instructions","quote":"wtf is instruction and task"},{"title":"Support multi-task prompts","quote":"instruct many tasks in one prompt"}]});
        let bres: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/tasks", &[], &[("authorization", &auth)], &batch.to_string().into_bytes(), "127.0.0.1")).body).unwrap();
        let bids: Vec<i64> = bres["ids"].as_array().unwrap().iter().filter_map(Value::as_i64).collect();
        assert_eq!(bids.len(), 2);
        let _ = handle(&hive, req("POST", "/api/tasks", &[], &[("authorization", &auth)], &json!({"agent":"antigravity:sess-b","project":"proj","mode":"external","title":"Session B task","quote":"b"}).to_string().into_bytes(), "127.0.0.1"));
        let open_a: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/tasks", &[("session", "sess-a"), ("open", "1")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert_eq!(open_a.len(), 2, "sess-a must see its 2 tasks and zero from sess-b");
        hive.end_task(bids[0], &json!({"done": true, "outcome": "Unified"})).unwrap();
        let open_a_mid: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/tasks", &[("session", "sess-a"), ("open", "1")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert_eq!(open_a_mid.len(), 1);
        assert_eq!(hive.db.get("select status from agents where name='antigravity:sess-a'", &[]).unwrap()["status"], "working", "agent must stay working while sibling tasks remain open");
        hive.end_task(bids[1], &json!({"done": true, "outcome": "Batched"})).unwrap();
        let open_a_end: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/tasks", &[("session", "sess-a"), ("open", "1")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert!(open_a_end.is_empty());
        assert_eq!(hive.db.get("select status from agents where name='antigravity:sess-a'", &[]).unwrap()["status"], "done");
        // Parakeet voice add-on settings persist across devices (local/vm/auto/mobile) and transcribe returns 503 cleanly when uninstalled.
        let vs: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/voice/settings", &[], &[("authorization", &auth)], br#"{"run_on":"vm","auto_paste":true,"copy_clipboard":true}"#, "127.0.0.1")).body).unwrap();
        assert_eq!(vs["settings"]["run_on"], "vm");
        assert_eq!(handle(&hive, req("POST", "/api/voice/transcribe", &[], &[("authorization", &auth)], &[0u8; 64], "127.0.0.1")).status, 503);
        // External harnesses can discover live device tools via GET /api/device/tools and reject non-device/hidden tools on POST /api/device/call.
        let dt: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/device/tools", &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert!(dt["tools"].as_array().unwrap().iter().any(|t| t["name"] == "browser_devices"));
        assert_eq!(handle(&hive, req("POST", "/api/device/call", &[], &[("authorization", &auth)], br#"{"tool":"mac_type_password","args":{}}"#, "127.0.0.1")).status, 400);
        // Move-to-Server workspace sync round-trip (POST/GET /api/projects/:slug/sync) + delayed server session scheduling (delay_minutes, model/effort).
        let snap = json!({"is_git":false,"remote":"","branch":"","commit":"","patch":"","files":[{"path":"src/main.rs","b64":hive_protocol::b64::encode(b"fn main() {}\n")}]});
        let s_up = handle(&hive, req("POST", "/api/projects/demo/sync", &[], &[("authorization", &auth)], &snap.to_string().into_bytes(), "127.0.0.1"));
        assert_eq!(s_up.status, 200);
        let s_up_v: Value = serde_json::from_slice(&s_up.body).unwrap();
        assert_eq!(s_up_v["files_synced"], 1);
        assert!(std::path::Path::new(s_up_v["path"].as_str().unwrap()).join("src/main.rs").exists());
        let s_dn = handle(&hive, req("GET", "/api/projects/demo/sync", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(s_dn.status, 200);
        assert_eq!(handle(&hive, req("POST", "/api/projects/..bad/sync", &[], &[("authorization", &auth)], &snap.to_string().into_bytes(), "127.0.0.1")).status, 400);
        let sched = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], &json!({"prompt":"Continue training","project":"demo","provider":"claude","model":"claude-fable-5-2","effort":"high","delay_minutes":15}).to_string().into_bytes(), "127.0.0.1"));
        assert_eq!(sched.status, 200);
        let sv: Value = serde_json::from_slice(&sched.body).unwrap();
        assert_eq!(sv["status"], "queued");
        assert_eq!(sv["delay_minutes"], 15);
        let st_row = hive.db.get("select status,model,effort,progress from tasks where id=?", args!(sv["id"].clone())).unwrap();
        assert_eq!(st_row["status"], "queued");
        assert_eq!(st_row["model"], "claude-fable-5-2");
        assert_eq!(st_row["effort"], "high");
        assert!(s(&st_row["progress"]).contains("15m"));
        // Rule telemetry, context injection, and proof fields flow from POST /api/rules/telemetry -> GET /api/state & task_receipt.
        let trule = ops::add_rule(&hive, "Run checks before stop", "always check", "").unwrap();
        let tel_tid = hive.add_task(0, &json!({"title":"Verify proof","mode":"external","agent":"claude:tel-sess"}));
        hive.log(0, tel_tid, 0, "check", "pass: cargo test");
        hive.log(0, tel_tid, 0, "check", "fail: clippy");
        hive.log(0, tel_tid, 0, "diff", "+12 -3 across 1 file");
        let tel_res = handle(&hive, req("POST", "/api/rules/telemetry", &[], &[("authorization", &auth)], &json!({"rule_ids":[trule],"passed":false,"trigger":"on_prompt","task_id":0,"session":"tel-sess","note":"matched prompt"}).to_string().into_bytes(), "127.0.0.1"));
        assert_eq!(tel_res.status, 200);
        assert_eq!(serde_json::from_slice::<Value>(&tel_res.body).unwrap()["task_id"], tel_tid);
        let rrow = hive.db.get("select hits, fails, last_hit from rules where id=?", args!(trule)).unwrap();
        assert_eq!((rrow["hits"].as_i64(), rrow["fails"].as_i64()), (Some(1), Some(1)));
        assert!(rrow["last_hit"].as_i64().unwrap_or(0) > 0);
        let state_after: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        let t_entry = state_after["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tel_tid).unwrap();
        assert_eq!((&t_entry["checks_passed"], &t_entry["checks_failed"], &t_entry["diff_stat"]), (&json!(1), &json!(1), &json!("+12 -3 across 1 file")));
        assert_eq!(t_entry["context_inject"]["trigger"], "on_prompt");
        assert_eq!(t_entry["context_inject"]["rule_ids"], json!([trule]));
        let rec_v = ops::task_receipt(&hive, tel_tid);
        assert_eq!((&rec_v["checks_passed"], &rec_v["checks_failed"], &rec_v["diff_stat"]), (&json!(1), &json!(1), &json!("+12 -3 across 1 file")));
        assert_eq!(rec_v["context_inject"]["note"], "matched prompt");
        let orch_rule = tools::orchestrator().into_iter().find(|t| t["name"] == "rule").unwrap();
        assert!(orch_rule["inputSchema"]["properties"]["check_cmd"].is_object() && orch_rule["inputSchema"]["properties"]["when"].is_object());
        // Reactive A2A long-poll inbox (?task=<id>&wait=5) wakes immediately when another session calls POST /api/tasks/:id/message.
        let wait_tid = hive.add_task(0, &json!({"title":"Wait for VM","mode":"external","agent":"antigravity:wait-sess"}));
        let (h_bg, auth_bg) = (hive.clone(), auth.clone());
        let waiter = std::thread::spawn(move || {
            handle(&h_bg, req("GET", "/api/inbox", &[("task", &wait_tid.to_string()), ("wait", "5")], &[("authorization", &auth_bg)], &[], "127.0.0.1"))
        });
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert_eq!(handle(&hive, req("POST", &format!("/api/tasks/{wait_tid}/message"), &[], &[("authorization", &auth)], br#"{"text":"badger-vm is online now"}"#, "127.0.0.1")).status, 200);
        let wake_res = waiter.join().unwrap();
        assert_eq!(wake_res.status, 200);
        let wake_v: Value = serde_json::from_slice(&wake_res.body).unwrap();
        let msgs = wake_v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1);
        assert!(s(&msgs[0]["text"]).contains("badger-vm is online now"));
        // Subsequent immediate poll sees zero unread messages (already marked seen=1).
        let empty_v: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/inbox", &[("task", &wait_tid.to_string())], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
        assert!(empty_v["messages"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn rule_code_refs_orphans_overrides_and_intent_audit_endpoints_work_end_to_end() {
        let (hive, state) = test_hive("tricorder-audit", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let repo = state.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
        git(&["init", "-q"]);
        let tag_prefix = concat!("@hive-rule", ":");
        std::fs::write(repo.join("src/main.rs"), format!("// {tag_prefix}R1 keep\n// {tag_prefix}R999 missing\nfn main() {{}}\n")).unwrap();
        std::fs::write(repo.join("README.md"), "# Demo\nTODO: clean me\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        let rid = ops::add_rule(&hive, "Keep main lean", "lean", "").unwrap();
        ops::set_rule_meta(&hive, rid, "", &json!({"path_glob":"src/*.rs"}));
        let repo_s = repo.to_string_lossy().to_string();
        let call = |m: &str, p: &str, q: &[(&str, &str)], body: Value| {
            let bytes = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
            let r = handle(&hive, req(m, p, q, &[("authorization", &auth)], &bytes, "127.0.0.1"));
            (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
        };

        // Override increments and flips noisy once threshold is hit.
        let (st1, o1) = call("POST", &format!("/api/rules/{rid}/override"), &[], Value::Null);
        assert_eq!((st1, o1["ok"].clone(), o1["overrides"].clone(), o1["noisy"].clone()), (200, json!(true), json!(1), json!(false)));
        let (st2, o2) = call("POST", &format!("/api/rules/{rid}/override"), &[], Value::Null);
        assert_eq!((st2, o2["overrides"].clone(), o2["noisy"].clone()), (200, json!(2), json!(true)));

        // GET /api/rules?folder=... returns code_refs, overrides, noisy.
        let (rs_st, rs_v) = call("GET", "/api/rules", &[("folder", &repo_s)], Value::Null);
        assert_eq!(rs_st, 200);
        let r1 = rs_v.as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap();
        assert_eq!((r1["overrides"].clone(), r1["noisy"].clone()), (json!(2), json!(true)));
        let refs = r1["code_refs"].as_array().unwrap();
        assert!(refs.iter().any(|c| c["kind"] == "tag" && c["path"] == "src/main.rs" && c["line"] == 1));
        assert!(refs.iter().any(|c| c["kind"] == "glob" && c["path"] == "src/main.rs" && c["line"] == 0));

        // GET /api/rules/orphans reports dangling @hive-rule:R999.
        let (os_st, os_v) = call("GET", "/api/rules/orphans", &[("folder", &repo_s)], Value::Null);
        assert_eq!(os_st, 200);
        let orphans = os_v.as_array().unwrap();
        assert_eq!(orphans.len(), 1);
        assert_eq!((orphans[0]["rule_id"].clone(), orphans[0]["line"].clone()), (json!(999), json!(2)));

        // GET /api/state includes enriched rules when a project folder is configured.
        ops::upsert_project_full(&hive, Actor::owner(), "demo", "Demo", "", None, Some(&repo_s), None).unwrap();
        let (st_code, state_v) = call("GET", "/api/state", &[], Value::Null);
        assert_eq!(st_code, 200);
        let st_rule = state_v["rules"].as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap();
        assert_eq!(st_rule["noisy"], true);
        assert!(!st_rule["code_refs"].as_array().unwrap().is_empty());

        // POST /api/audit/intent runs static audit and persists summary into objects(kind="intent_audit").
        let (au_st, au_v) = call("POST", "/api/audit/intent", &[], json!({"folder": repo_s}));
        assert_eq!((au_st, au_v["ok"].clone()), (200, json!(true)));
        let findings = au_v["findings"].as_array().unwrap();
        assert!(findings.iter().any(|f| f["kind"] == "orphan_rule_tag") && findings.iter().any(|f| f["kind"] == "stale_todo"));
        let saved = ops::list_objects(&hive, "intent_audit", "", "", "", 10);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0]["data"]["total"], json!(findings.len()));
        std::fs::remove_dir_all(state).ok();
    }
}

pub mod tools {
    use hive_protocol::{n, s, tool};
    use serde_json::{json, Value};

    fn memory_tool() -> Value {
        tool(
            "memory",
            "Structured facts, contacts, and verified site playbooks with FTS5 search; never store secrets.",
            json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|delete"),"tier":s("profile|contact|playbook|''"),"query":s("query"),"key":s("key"),"value":s("value"),"id":n("id"),"name":s("name"),"relation":s("relation"),"email":s("email"),"phone":s("phone"),"org":s("org"),"notes":s("notes"),"host":s("host"),"title":s("title"),"steps":s("steps"),"selectors":s("CSS/ARIA"),"ok":{"type":"boolean"}}),
            &["action"],
        )
    }

    fn objects_tool() -> Value {
        tool(
            "objects",
            "Generalized structured JSON object engine (FTS5 search, scoping, triggers, optional HTML views) for any built-in or agent-defined kind (e.g. fact, job_application, flight_watch) plus privacy-scrubbed core bug/gap feedback (action='feedback'). Never store secrets.",
            json!({"action":s("list|search|put|update|delete|feedback"),"id":n("object id"),"kind":s("object kind slug"),"scope":s("project:|folder:|site:|app:|''"),"status":s("open|done|archived"),"title":s("short title"),"query":s("FTS5 search query"),"data":{"type":"object","description":"Structured JSON payload"},"when":{"type":"object","description":"Optional deterministic JSON condition"},"check_cmd":s("optional verification command"),"view_html":s("optional self-contained HTML view"),"category":s("bug|ux|gap|perf|harness (for feedback)"),"component":s("component name (for feedback)"),"detail":s("details (for feedback)")}),
            &["action"],
        )
    }

    fn ui_tool() -> Value {
        let list = |d: &str| json!({"type":"array","items":{"type":"string"},"description":d});
        tool(
            "ui",
            "Give the owner something to see and directly manipulate instead of chat. Let terminal commands and open-source engines (ffmpeg, ImageMagick, DuckDB, any CLI or GitHub tool) do the work underneath, and put an interactive HTML view on top. Search the community Marketplace first (`search_addons`, ranked by votes) and put a fitting interface on the task in one step with `use_interface` (slug + this task's `state`); write HTML with `task_view` when nothing fits, and share what you build with `publish_app`. Every view gets Hive's Design Kit (tokens --bg --surface --line --fg --muted --honey; classes hive-card hive-clip hive-pill hive-trim hive-row hive-tag; styled buttons, range sliders, checkboxes) and `window.hive` {taskId, state, action(payload), setState(patch), openNative(target), point()}: wire every control to `hive.action({kind, ...values})`, which reaches you as a message with the exact values to re-run, and remember control positions with `hive.setState`. Stored media plays from `/api/files/<id>`.",
            json!({"action":s("task_view|use_interface|publish_app|list_apps|export_addon|search_addons|install_addon"),"task":n("task id (defaults to your task)"),"slug":s("app/interface slug or https:// url"),"query":s("marketplace search query"),"title":s("app title"),"description":s("summary"),"html":s("self-contained HTML"),"state":{"type":"object","description":"what the view's controls start from (task_view, use_interface)"},"kind":s("interface|addon (publish_app)"),"category":s("e.g. video, files, decisions"),"tags":list("search tags"),"oss_engines":list("CLI/OSS engines the interface drives, e.g. ffmpeg"),"author":s("who made it"),"repo_url":s("source repo")}),
            &["action"],
        )
    }

    fn history_tool() -> Value {
        tool(
            "history",
            "Search past requests and outcomes.",
            json!({"query":s("text"),"project":s("slug"),"before":n("cursor")}),
            &["query", "project", "before"],
        )
    }

    pub fn orchestrator() -> Vec<Value> {
        vec![
            tool(
                "inspect",
                "Inspect live project, task, request, rules, or workers (with elapsed/idle/last_event).",
                json!({"kind":s("project|task|request|rules|worker"),"id":n("id"),"name":s("slug/scope")}),
                &["kind", "id", "name"],
            ),
            history_tool(),
            memory_tool(),
            objects_tool(),
            tool(
                "manage_worker",
                "Supervise workers live: check_in, message, grant nodes, start queued, or drop.",
                json!({"action":s("check_in|message|grant|start|drop"),"task":n("task id"),"text":s("message"),"nodes":{"type":"array","items":{"type":"string"}}}),
                &["action", "task"],
            ),
            tool(
                "rule",
                "Add, update, replace, or delete scoped owner rules (optional `when` JSON trigger and executable `check_cmd`).",
                json!({"action":s("add|update|delete"),"id":n("rule id"),"text":s("rule"),"quote":s("owner words"),"scope":s("project:|folder:|site:|app:|node: or ''"),"replaces":n("old rule id"),"check_cmd":s("optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Optional deterministic trigger JSON: {event, path_glob, keywords}"}}),
                &["action"],
            ),
            tool(
                "lock",
                "Lock Hive repo files before direct self-editing until turn ends.",
                json!({"files":{"type":"array","items":{"type":"string"}}}),
                &["files"],
            ),
            tool(
                "reinstall",
                "Test workspace, build hive-server, and restart after your reply is saved.",
                json!({"pull":{"type":"boolean","description":"Pull origin/main first when clean on main (default false)."}}),
                &[],
            ),
            ui_tool(),
        ]
    }

    pub fn worker(nodes: &[String]) -> Vec<Value> {
        let has = |k: &str| nodes.iter().any(|n| n == k);
        let mut t = vec![
            tool(
                "report_progress",
                "Report milestone or blocker to owner & orchestrator.",
                json!({"phase":s("plan|working|verifying|blocked"),"summary":s("progress & next step"),"blocker":s("optional blocker")}),
                &["phase", "summary"],
            ),
            tool(
                "handoff",
                "Agent-to-agent bus: list live sessions (action='list') or send typed message/handoff to another active session/task (max 2 hops).",
                json!({"action":s("send|list"),"task":n("target task/session id"),"kind":s("artifact|fact|lock_release|question"),"text":s("payload")}),
                &[],
            ),
            tool(
                "request_help",
                "Escalate to orchestrator or pop up a clickable Touch ID / CAPTCHA rescue HUD on Mac (kind='rescue', target_app, target_url).",
                json!({"kind":s("orchestrator|capability|propose_task|rescue"),"text":s("details"),"node":s("node kind"),"target_app":s("app to jump to on rescue"),"target_url":s("tab URL to focus on rescue")}),
                &["kind", "text"],
            ),
            history_tool(),
            memory_tool(),
            objects_tool(),
            tool(
                "rule",
                "Save a deterministic scoped owner rule (optional `when` JSON condition: event/path_glob/keywords, and optional executable `check_cmd` verified by Stop hooks).",
                json!({"text":s("rule"),"quote":s("owner words"),"scope":s("project:|folder:|site:|app:|node: or ''"),"check_cmd":s("optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Optional deterministic trigger JSON: {event, path_glob, keywords}"}}),
                &["text", "quote", "scope"],
            ),
            ui_tool(),
        ];
        if nodes.is_empty() || has("vm") || has("browser") || has("mac") || has("windows") {
            t.push(tool("type_password", "Blind-type vault login or confirmed card (confirmed=true).", json!({"site":s("site/card"),"username":s("user"),"tool":s("''|browser_type|mac_input|windows_input"),"args":s("JSON"),"kind":s("login|card"),"field":s("number|exp|cvv|zip|cardholder"),"confirmed":{"type":"boolean"}}), &["site", "username", "tool", "args"]));
        }
        if has("browser") {
            t.push(tool("browser_devices", "List browser devices.", json!({}), &[]));
            t.push(tool(
                "page_code",
                "Attach Meta-extension CSS/JS to a site rule.",
                json!({"rule":n("rule id"),"css":s("CSS"),"js":s("JS")}),
                &["rule", "css", "js"],
            ));
        }
        if has("hive") {
            t.push(tool(
                "lock",
                "Lock repo files until turn ends.",
                json!({"files":{"type":"array","items":{"type":"string"}}}),
                &["files"],
            ));
            t.push(tool(
                "reinstall",
                "Test workspace, build hive-server, and restart Hive server.",
                json!({"pull":{"type":"boolean","description":"Pull origin/main first when clean on main (default false)."}}),
                &[],
            ));
        }
        t
    }

    pub fn for_mcp(t: &Value) -> Value {
        let mut out = json!({"name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]});
        if matches!(t["name"].as_str(), Some("inspect" | "history" | "browser_devices")) {
            out["annotations"] = json!({"readOnlyHint": true});
        }
        out
    }
}
