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

const DASHBOARD: &str = include_str!("../../product/index.html");
const ICON: &[u8] = include_bytes!("../../product/icon.png");
const MANIFEST: &str = r##"{"name":"Hive","short_name":"Hive","start_url":"./","display":"standalone","background_color":"#161412","theme_color":"#161412","icons":[{"src":"icon.png","sizes":"180x180","type":"image/png"}]}"##;

fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}
pub fn hash(t: &str) -> String {
    Sha256::digest(t.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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
    !t.is_empty()
        && hive
            .db
            .get("select 1 from tokens where hash=?", args!(hash(t)))
            .is_some()
}
fn authed(hive: &Hive, req: &Req) -> bool {
    valid(hive, &token(req))
}
fn phones(hive: &Hive, req: &Req) -> bool {
    let k = std::fs::read_to_string(hive.state.join("phone-token")).unwrap_or_default();
    !k.is_empty() && token(req) == k
}
fn new_token(hive: &Hive, node: &str) -> String {
    let t = random(24);
    hive.db.run(
        "insert into tokens(hash, node, at) values(?,?,?)",
        args!(hash(&t), node, now()),
    );
    t
}

fn owners(hive: &Hive, req: &Req) -> bool {
    let host = req.headers.get("host").map(String::as_str).unwrap_or("");
    let (name, port) = match host.strip_prefix('[') {
        Some(v6) => v6
            .split_once(']')
            .map(|(n, p)| (n, p.trim_start_matches(':')))
            .unwrap_or((v6, "")),
        None => host.split_once(':').unwrap_or((host, "")),
    };
    let name = name.to_ascii_lowercase();
    if !req.peer.starts_with("127.0.0.1") {
        return false;
    }
    if req.headers.contains_key("x-forwarded-for") {
        let ours = crate::tailnet::address(&hive.state).is_some_and(|a| {
            a.trim_start_matches("http://")
                .trim_end_matches('/')
                .eq_ignore_ascii_case(&name)
        }) || name
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
            || name
                .parse::<std::net::Ipv6Addr>()
                .is_ok_and(|ip| ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0]);
        ours && (port.is_empty() || port == "80")
            && req
                .headers
                .get("x-hive-tailnet-owner")
                .is_some_and(|v| v == "1")
    } else {
        ["127.0.0.1", "localhost", "::1"].contains(&name.as_str())
            && hive.local.rsplit(':').next() == Some(port)
    }
}

fn phone_pairing(hive: &Arc<Hive>) -> Result<(String, String), Res> {
    let addr = crate::tailnet::address(&hive.state).ok_or_else(|| {
        Res::err(
            409,
            "Hive Server has no address yet; try again in a minute.",
        )
    })?;
    let f = hive.state.join("phone-token");
    let key = std::fs::read_to_string(&f)
        .ok()
        .filter(|k| k.len() >= 40)
        .unwrap_or_else(|| {
            let k = random(32);
            crate::private(&f, &k);
            k
        });
    hive.start_phone();
    Ok((
        format!("{}/phone/device", addr.replacen("http://", "ws://", 1)),
        key,
    ))
}

fn ok_or(r: Result<Value, String>, code: u16) -> Res {
    match r {
        Ok(v) => Res::json(&v),
        Err(e) => Res::err(code, &e),
    }
}

pub fn handle(hive: &Arc<Hive>, req: Req) -> Res {
    let parts: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    let m = req.method.as_str();
    match (m, parts.as_slice()) {
        ("GET", [""]) => return Res::new(200, "text/html; charset=utf-8", DASHBOARD),
        ("GET", ["figtree.woff2"]) => {
            return Res::new(
                200,
                "font/woff2",
                include_bytes!("../../product/figtree.woff2").as_slice(),
            )
        }
        ("GET", ["icon.png"]) => return Res::new(200, "image/png", ICON),
        ("GET", ["manifest.json"]) => return Res::new(200, "application/manifest+json", MANIFEST),
        ("GET", ["api", "vm", "client.js"]) => {
            return Res::new(
                200,
                "text/javascript",
                include_bytes!("../../product/remote-screen.js").as_slice(),
            )
        }
        ("GET", ["health"]) => return Res::json(&json!({"ok":true,"version":hive.version})),
        ("POST", ["api", "login"]) => {
            if !owners(hive, &req) {
                return Res::err(
                    403,
                    "Open your dashboard on your Tailscale account or Hive Server.",
                );
            }
            return Res::json(&json!({"ok":true})).header(
                "Set-Cookie",
                &format!(
                    "hive={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000",
                    new_token(hive, "dashboard")
                ),
            );
        }
        ("GET", ["phone", "device"]) => {
            if !phones(hive, &req) {
                return Res::err(401, "Invalid iPhone key.");
            }
            let accept = hive_phone::accept(
                req.headers
                    .get("sec-websocket-key")
                    .map(String::as_str)
                    .unwrap_or(""),
            );
            let mut res = Res::new(101, "", "")
                .header("Upgrade", "websocket")
                .header("Connection", "Upgrade")
                .header("Sec-WebSocket-Accept", &accept);
            let (ver, bld) = (
                req.headers
                    .get("x-hive-version")
                    .cloned()
                    .unwrap_or_default(),
                req.headers
                    .get("x-hive-build")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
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
        ("GET" | "DELETE", ["mcp", _]) => {
            return Res::new(405, "application/json", "").header("Allow", "POST")
        }
        ("POST", ["api", "pair", "tailnet"] | ["api", "phone", "tailnet"]) => {
            if !owners(hive, &req) {
                return Res::err(403, "Only your own Tailscale devices can join.");
            }
            if parts[1] == "phone" {
                return phone_pairing(hive)
                    .map(|(u, t)| Res::json(&json!({"url":u,"token":t})))
                    .unwrap_or_else(|e| e);
            }
            let b = req.json();
            return Res::json(
                &json!({"token": new_token(hive, &format!("{}:{}", s(&b["kind"]), s(&b["name"])))}),
            );
        }
        ("GET", ["api", "server", "backup"]) => {
            if !(owners(hive, &req) || authed(hive, &req)) {
                return Res::err(403, "Owner only.");
            }
            return match crate::migrate::export(&hive.db, &hive.state) {
                Ok(b) => Res::new(200, "application/x-tar", b).header(
                    "Content-Disposition",
                    "attachment; filename=\"hive-backup.tar\"",
                ),
                Err(e) => Res::err(500, &e),
            };
        }
        ("POST", ["api", "server", "retire"]) => {
            if !(owners(hive, &req) || authed(hive, &req)) {
                return Res::err(403, "Owner only.");
            }
            let m = s(&req.json()["moved_to"]);
            let dest = (!m.trim().is_empty()).then(|| m.trim().to_string());
            *hive.moved_to.lock().unwrap() = Some(dest.clone().unwrap_or_else(|| "auto".into()));
            hive.bump();
            return match crate::migrate::retire(&hive.state, dest.as_deref(), true) {
                Ok(()) => Res::json(&json!({"ok":true,"moved_to":dest})),
                Err(e) => Res::err(500, &e),
            };
        }
        _ => {}
    }
    if !authed(hive, &req) {
        return Res::err(401, "Sign in to Hive first.");
    }
    let (b, id) = (req.json(), |i: usize| {
        parts
            .get(i)
            .and_then(|x| x.parse::<i64>().ok())
            .unwrap_or(0)
    });
    match (m, parts.as_slice()) {
        ("GET", ["api", "me"]) => Res::json(&json!({"ok":true,"version":hive.version})),
        ("GET", ["api", "server", "info"]) => Res::json(&json!({"address":crate::tailnet::address(&hive.state),"os":std::env::consts::OS,"engine":hive.engine_name(),"version":hive.version,"peers":crate::tailnet::peers(&hive.state)})),
        ("POST", ["api", "server", "restore"]) => match crate::migrate::restore(&hive.state, &req.body) { Ok(v) => { crate::migrate::schedule_restart(); Res::json(&v) } Err(e) => Res::err(400, &e) },
        ("POST", ["api", "server", "pull"]) => {
            let from = s(&b["from"]).trim().to_string(); if from.is_empty() { return Res::err(400, "Give the old Hive Server's address."); }
            let bytes = match crate::tailnet::pull_backup(&hive.state, &from) { Ok(b) => b, Err(e) => return Res::err(502, &e) };
            let mut res = match crate::migrate::restore(&hive.state, &bytes) { Ok(v) => v, Err(e) => return Res::err(400, &e) };
            if b["retire"].as_bool().unwrap_or(true) {
                match crate::tailnet::retire_peer(&hive.state, &from, crate::tailnet::address(&hive.state).as_deref()) { Ok(()) => { res["retired_old"] = json!(true); } Err(e) => { res["retired_old"] = json!(false); res["retire_warning"] = json!(e); } }
            }
            res["moved_from"] = json!(from); crate::migrate::schedule_restart(); Res::json(&res)
        }
        ("POST", ["api", "requests"]) => {
            let text = s(&b["text"]); if text.trim().is_empty() { return Res::err(400, "Say what you want."); }
            let rid = hive.db.run("insert into requests(at,node,agent,text,context) values(?,?,?,?,?)", args!(now(), s(&b["node"]), s(&b["agent"]), text, b["context"].clone()));
            hive.log(0, 0, rid, &format!("owner via {}", s(&b["node"])), &text); hive.bump();
            if req.q("wait") != "1" { return Res::json(&json!({"id":rid})); }
            hive.wait_until(170_000, || hive.db.get("select * from requests where id=? and status not in ('new','planning')", args!(rid)));
            let r = hive.db.get("select * from requests where id=?", args!(rid)).unwrap_or(json!({}));
            let tasks = hive.db.all("select id,title,quote,status from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who='owner')", args!(rid));
            let c = &b["context"];
            let rules = ops::rules_for(hive, &[s(&b["node"])], &s(&c["site"]), &s(&c["app"]), &s(&c["folder"]), &s(&c["project"]));
            Res::json(&json!({"id":rid,"status":r["status"],"reply":r["reply"],"tasks":tasks,"rules":rules}))
        }
        ("GET", ["api", "requests", _]) => match hive.db.get("select id,status,reply from requests where id=?", args!(id(2))) {
            Some(r) => Res::json(&json!({"request":r,"tasks":hive.db.all("select id,title,status,outcome,why,need from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who='owner')", args!(id(2)))})),
            None => Res::err(404, "There is no such request."),
        },
        ("GET", ["api", "instructions", name]) => match hive.prompt(name) { Some(t) => Res::json(&json!({"text":t})), None => Res::err(404, "No such instructions.") },
        ("PUT", ["api", "instructions", name]) => ok_or(hive.set_prompt(name, &s(&b["text"])).map(|()| json!({"ok":true})), 400),
        ("GET", ["api", "orchestrator"]) if req.q("page") == "recent" => {
            let mut rows = hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id<? and l.agent_id=0 and (l.task_id=0 or l.who in ('hive','worker','handoff')) order by l.id desc limit 25", args!(req.q("before").parse::<i64>().unwrap_or(i64::MAX)));
            rows.reverse(); Res::json(&json!(rows))
        }
        ("GET", ["api", "orchestrator"]) => Res::json(&json!(hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id>? and l.agent_id=0 and (l.task_id=0 or l.who in ('hive','worker','handoff')) order by l.id limit 2000", args!(id_q(&req, "after"))))),
        ("GET", ["api", "state"]) => Res::json(&json!({
            "version": hive.version, "projects": ops::list_projects(hive), "planner_usage": hive.db.usage_for(0), "locks": hive.locks(), "now": now(),
            "tasks": hive.db.all("select t.*, (select max(id) from log where task_id=t.id and agent_id>0 and who in ('agent','done','needs you')) as latest_message from tasks t where coalesce(t.quote,'')!='Imported session' order by id desc", &[]),
            "agents": hive.db.all("select a.*, t.title from agents a left join tasks t on t.id=a.task_id where (a.kind!='claude' or exists (select 1 from tasks real where real.agent_id=a.id and coalesce(real.quote,'')!='Imported session')) and (a.status in ('working','idle') or exists (select 1 from tasks q where q.agent_id=a.id and q.status='queued')) order by a.id desc", &[]),
            "nodes": hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version from nodes order by seen desc", &[]),
            "requests": if req.q("view") == "dashboard" { vec![] } else { hive.db.all("select * from requests order by id desc limit 30", &[]) },
        })),
        ("GET", ["api", "projects"]) => Res::json(&json!(ops::list_projects(hive))),
        ("POST", ["api", "projects"]) => ok_or(ops::upsert_project_full(hive, Actor::owner(), &s(&b["slug"]), &s(&b["title"]), &s(&b["summary"]), b.get("default_nodes"), b["path"].as_str(), b["node"].as_str()), 400),
        ("DELETE", ["api", "projects", slug]) => { hive.db.run("delete from projects where slug=?", args!(slug)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "workspace"]) => ok_or(crate::workspace::handle(hive, &b), 400),
        ("GET", ["api", "inspect"]) => ok_or(ops::inspect(hive, req.q("kind"), id_q(&req, "id"), req.q("name")), 400),
        ("GET", ["api", "tasks"]) => Res::json(&json!(hive.db.all("select * from tasks where status=? order by updated desc limit 200", args!(if req.q("status").is_empty() { "done" } else { req.q("status") })))),
        ("GET", ["api", "tasks", _, "context"]) => ok_or(hive.session_context(id(2)), 409),
        ("GET", ["api", "tasks", _]) => {
            let task = hive.db.get("select * from tasks where id=?", args!(id(2)));
            let usage = task.as_ref().and_then(|t| t["agent_id"].as_i64()).and_then(|aid| hive.db.usage_for(aid));
            Res::json(&json!({"task":task,"usage":usage,"log":hive.db.all("select * from log where id>?2 and task_id=?1 and agent_id>0 order by id limit 2000", args!(id(2), id_q(&req, "after")))}))
        }
        ("POST", ["api", "tasks"]) => Res::json(&json!({"id": hive.add_task(b["request"].as_i64().unwrap_or(0), &b)})),
        ("POST", ["api", "tasks", _, "grant"]) => ok_or(ops::grant_nodes(hive, Actor::owner(), id(2), &crate::hive::list(&b["nodes"])).map(|n| json!({"ok":true,"nodes":n})), 400),
        ("POST", ["api", "tasks", _, "message"]) => ok_or(hive.message_task(id(2), 0, &s(&b["text"]), "owner").map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "end"]) => ok_or(hive.end_task(id(2), &b).map(|()| json!({"ok":true})), 400),
        ("POST", ["api", "tasks", _, "drop"]) => { hive.drop_task(id(2)); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "tasks", _, "start"]) => ok_or(hive.start_now(id(2)).map(|()| json!({"ok":true})), 409),
        ("GET", ["api", "log"]) => Res::json(&json!(hive.db.all("select * from log where id > ? and (?=0 or request_id=?) order by id desc limit ?", args!(id_q(&req, "after"), id_q(&req, "request"), id_q(&req, "request"), req.q("limit").parse::<i64>().unwrap_or(300))))),
        ("GET", ["api", "rules"]) => Res::json(&json!(if [req.q("site"), req.q("folder"), req.q("app"), req.q("node"), req.q("project")].iter().all(|x| x.is_empty()) { hive.db.all("select * from rules where active=1 order by id", &[]) } else { ops::rules_for(hive, &[req.q("node").into()], req.q("site"), req.q("app"), req.q("folder"), req.q("project")) })),
        ("POST", ["api", "rules"]) => ok_or(ops::add_rule_replacing(hive, &s(&b["text"]), &s(&b["quote"]), &s(&b["scope"]), b["replaces"].as_i64().unwrap_or(0)).map(|rid| json!({"id":rid})), 400),
        ("PUT" | "PATCH", ["api", "rules", _]) => ok_or(ops::update_rule(hive, Actor::owner(), id(2), b.get("text").and_then(Value::as_str), b.get("scope").and_then(Value::as_str)), 400),
        ("DELETE", ["api", "rules", _]) => ok_or(ops::delete_rule(hive, Actor::owner(), id(2)).map(|()| json!({"ok":true})), 403),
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
        ("GET", ["api", "info"]) => Res::json(&json!(hive.db.all("select key, value, updated from memory where tier='profile' order by key", &[]))),
        ("POST", ["api", "info"]) => ok_or(ops::info(hive, &s(&b["key"]), &s(&b["value"])).map(|_| json!({"ok":true})), 400),
        ("GET", ["api", "memory"]) => ok_or(ops::memory(hive, &if req.q("q").is_empty() { json!({"action":"get","tier":req.q("tier"),"key":req.q("key"),"host":req.q("host")}) } else { json!({"action":"search","query":req.q("q"),"tier":req.q("tier"),"limit":req.q("limit").parse::<i64>().unwrap_or(10)}) }), 400),
        ("POST", ["api", "memory"]) => ok_or(ops::memory(hive, &b), 400),
        ("GET", ["api", "files"]) => Res::json(&json!(hive.db.all("select * from files order by id desc limit 500", &[]))),
        ("POST", ["api", "files"]) => Res::json(&json!({"path": hive.save_file(if req.q("name").is_empty() { "upload" } else { req.q("name") }, &req.body, if req.q("node").is_empty() { "dashboard" } else { req.q("node") }).to_string_lossy()})),
        ("GET", ["api", "files", _]) => match hive.db.get("select * from files where id=?", args!(id(2))) {
            Some(f) => match std::fs::read(hive.state.join("files").join(format!("{}-{}", id(2), s(&f["name"])))) { Ok(d) => Res::new(200, mime(&s(&f["name"])), d).header("Content-Disposition", &format!("inline; filename=\"{}\"", s(&f["name"]))), Err(_) => Res::err(404, "file gone") },
            None => Res::err(404, "no such file"),
        },
        ("GET", ["api", "db"]) => Res::json(&json!(hive.db.tables().iter().map(|t| json!({"table":t,"rows":hive.db.get(&format!("select count(*) n from {t}"), &[]).map(|r| r["n"].clone()).unwrap_or(json!(0))})).collect::<Vec<_>>())),
        ("GET", ["api", "db", tbl]) => if !hive.db.tables().iter().any(|t| t == tbl) || *tbl == "tokens" { Res::err(404, "no such table") } else { Res::json(&json!(hive.db.all(&format!("select * from {tbl} order by rowid desc limit ? offset ?"), args!(req.q("limit").parse::<i64>().unwrap_or(100), id_q(&req, "offset"))))) },
        ("GET", ["api", "tools"]) => Res::json(&json!([json!({"node":"orchestrator (agent)","tools":crate::tools::orchestrator()}), json!({"node":"worker (cloud)","tools":crate::tools::worker(&["vm".into(),"browser".into(),"hive".into()])})].into_iter().chain(hive.db.all("select id,kind,coalesce(display_name,name) as name,tools from nodes order by kind", &[]).into_iter().map(|n| json!({"node":format!("{} ({})", s(&n["kind"]), s(&n["name"])),"tools":serde_json::from_str::<Value>(&s(&n["tools"])).unwrap_or(json!([]))}))).collect::<Vec<_>>())),
        ("GET", ["api", "vm", "control"]) => crate::vm::control(&req, owners(hive, &req)),
        ("GET", ["api", "vm", "credentials"]) => match std::fs::read_to_string("/home/ubuntu/.vnc/vm-screen.passwd") { Ok(p) => Res::json(&json!({"password":p.trim()})), Err(_) => Res::err(503, "VNC not configured.") },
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
            hive.bump(); Res::json(&json!({"ok":true,"version":hive_protocol::DEVICES}))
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
        ("POST", ["api", "sessions", "stream"]) => ok_or(crate::sessions::ingest(hive, &b), 400),
        ("GET", ["api", "inbox"]) => {
            let aid = hive.db.get("select id from agents where kind='claude' and name in (?1,'claude:'||?1,'codex:'||?1,'antigravity:'||?1) order by id desc limit 1", args!(req.q("session"))).and_then(|r| r["id"].as_i64()).unwrap_or(0);
            if aid > 0 { hive.external_check_in(aid); }
            let rows = hive.db.all("select id,to_agent as agent_id,text,at,seen from messages where to_agent=? and kind='inbox' and seen=0 order by id", args!(aid));
            hive.db.run("update messages set seen=1 where to_agent=? and kind='inbox' and seen=0", args!(aid));
            Res::json(&json!({"messages":rows,"tasks":hive.db.all("select id,title,status from tasks where agent_id=? and status in ('working','needs')", args!(aid))}))
        }
        ("POST", ["api", "reinstall"]) => match ops::reinstall(hive, Actor::owner()) {
            Ok(v) => Res::json(&json!({"ok": true, "text": v.message, "commit": v.commit})),
            Err(e) => Res::err(500, &e),
        },
        ("GET", ["api", "sites", name, "data"]) => Res::new(200, "application/json", std::fs::read(hive.state.join("sites").join(clean(name)).join("data.json")).unwrap_or(b"{}".to_vec())),
        ("PUT", ["api", "sites", name, "data"]) => { let d = hive.state.join("sites").join(clean(name)); std::fs::create_dir_all(&d).ok(); std::fs::write(d.join("data.json"), &req.body).ok(); Res::json(&json!({"ok":true})) }
        ("GET", ["sites", name, rest @ ..]) => {
            let mut p = hive.state.join("sites").join(clean(name));
            for seg in rest { if !seg.is_empty() && *seg != ".." { p.push(seg); } }
            if p.is_dir() { p.push("index.html"); }
            match std::fs::read(&p) { Ok(d) => Res::new(200, mime(&p.to_string_lossy()), d), Err(_) => Res::err(404, "not found") }
        }
        _ => Res::err(404, "no such route"),
    }
}

fn id_q(req: &Req, k: &str) -> i64 {
    req.q(k).parse().unwrap_or(0)
}
fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}
fn mime(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_owners_own_devices_and_this_computer_sign_in() {
        let state = std::env::temp_dir().join(format!("hive-owners-test-{}", std::process::id()));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("tailnet.json"),
            r#"{"address":"http://hive.tail1234.ts.net"}"#,
        )
        .unwrap();
        let hive = Hive::new(
            crate::db::Db::open(":memory:"),
            state.clone(),
            None,
            crate::hive::Engine::Codex {
                cmd: String::new(),
                env: vec![],
            },
            String::new(),
            "http://127.0.0.1:8790".into(),
        );
        let request = |path: &str, peer: &str, headers: &[(&str, &str)]| Req {
            method: "POST".into(),
            path: path.into(),
            query: Default::default(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: br#"{"kind":"mac","name":"Mac"}"#.to_vec(),
            peer: peer.into(),
        };
        let owner = [
            ("host", "hive.tail1234.ts.net"),
            ("x-forwarded-for", "100.64.0.2"),
            ("x-hive-tailnet-owner", "1"),
        ];
        let shared = [
            ("host", "hive.tail1234.ts.net"),
            ("x-forwarded-for", "100.64.0.3"),
        ];
        let via = |host: &'static str| {
            [
                ("host", host),
                ("x-forwarded-for", "100.64.0.2"),
                ("x-hive-tailnet-owner", "1"),
            ]
        };
        for path in ["/api/login", "/api/pair/tailnet"] {
            for ok in [
                via("hive.tail1234.ts.net"),
                via("HIVE.tail1234.ts.net:80"),
                via("100.101.1.2"),
                via("[fd7a:115c:a1e0::1]"),
            ] {
                assert_eq!(handle(&hive, request(path, "127.0.0.1", &ok)).status, 200);
            }
            for here in ["127.0.0.1:8790", "localhost:8790", "[::1]:8790"] {
                assert_eq!(
                    handle(&hive, request(path, "127.0.0.1", &[("host", here)])).status,
                    200
                );
            }
            for bad in [
                request(path, "127.0.0.1", &shared),
                request(path, "127.0.0.1", &via("evil.example")),
                request(path, "127.0.0.1", &via("hive.other.ts.net")),
                request(path, "127.0.0.1", &[("host", "elsewhere.example:8790")]),
                request(path, "127.0.0.1", &[("host", "127.0.0.1:9999")]),
                request(path, "192.0.2.1", &owner[2..]),
            ] {
                assert_eq!(handle(&hive, bad).status, 403);
            }
        }
        let login = handle(&hive, request("/api/login", "127.0.0.1", &owner));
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
        let state = std::env::temp_dir().join(format!("hive-ops-api-test-{}", std::process::id()));
        std::fs::create_dir_all(&state).unwrap();
        let hive = Hive::new(
            crate::db::Db::open(":memory:"),
            state.clone(),
            None,
            crate::hive::Engine::Codex {
                cmd: String::new(),
                env: vec![],
            },
            String::new(),
            String::new(),
        );
        let key = new_token(&hive, "test");
        let call = |method: &str, path: &str, query: &[(&str, &str)], body: Value| {
            let res = handle(
                &hive,
                Req {
                    method: method.into(),
                    path: path.into(),
                    query: query
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                    headers: [("authorization".into(), format!("Bearer {key}"))]
                        .into_iter()
                        .collect(),
                    body: if body.is_null() {
                        vec![]
                    } else {
                        body.to_string().into_bytes()
                    },
                    peer: "192.0.2.10".into(),
                },
            );
            (
                res.status,
                serde_json::from_slice::<Value>(&res.body).unwrap_or(Value::Null),
            )
        };
        assert_eq!(
            call(
                "POST",
                "/api/projects",
                &[],
                json!({"slug":"web","title":"Web App","summary":"Frontend"})
            )
            .0,
            200
        );
        assert_eq!(
            call("GET", "/api/projects", &[], Value::Null),
            (200, json!(call("GET", "/api/projects", &[], Value::Null).1))
        );
        assert_eq!(
            call("GET", "/api/projects", &[], Value::Null).1[0]["slug"],
            "web"
        );
        let tid = hive.add_task(0, &json!({"title":"UI","project":"web","nodes":["vm"]}));
        hive.db.run(
            "insert into nodes(id,kind,name,tools,seen) values('b1','browser','Safari','[]',?)",
            args!(crate::db::now()),
        );
        assert_eq!(
            call(
                "POST",
                &format!("/api/tasks/{tid}/grant"),
                &[],
                json!({"nodes":["browser"]})
            )
            .1["nodes"],
            json!(["vm", "browser"])
        );
        assert_eq!(
            call(
                "GET",
                "/api/inspect",
                &[("kind", "project"), ("name", "web")],
                Value::Null
            )
            .1["project"]["title"],
            "Web App"
        );
        let tools = call("GET", "/api/tools", &[], Value::Null).1;
        let has_tool = |node: &str, name: &str| {
            tools.as_array().unwrap().iter().any(|g| {
                g["node"] == node
                    && g["tools"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|t| t["name"] == name)
            })
        };
        assert!(
            has_tool("orchestrator (agent)", "inspect") && has_tool("worker (cloud)", "handoff")
        );
        assert_eq!(
            call("GET", "/api/instructions/worker", &[], Value::Null).1["text"],
            call("GET", "/api/instructions/agent", &[], Value::Null).1["text"]
        );
        std::fs::remove_dir_all(state).ok();
    }
    #[test]
    fn server_backup_requires_owner_or_auth_and_hello_returns_410_when_moved() {
        let state =
            std::env::temp_dir().join(format!("hive-migrate-api-test-{}", std::process::id()));
        std::fs::create_dir_all(&state).unwrap();
        let hive = Hive::new(
            crate::db::Db::open(&state.join("hive.db").to_string_lossy()),
            state.clone(),
            None,
            crate::hive::Engine::Codex {
                cmd: String::new(),
                env: vec![],
            },
            "test".into(),
            "http://127.0.0.1:8790".into(),
        );
        let key = new_token(&hive, "mac:Mac");
        assert_eq!(
            handle(
                &hive,
                Req {
                    method: "GET".into(),
                    path: "/api/server/backup".into(),
                    query: Default::default(),
                    headers: Default::default(),
                    body: vec![],
                    peer: "192.0.2.10".into()
                }
            )
            .status,
            403
        );
        let bak = handle(
            &hive,
            Req {
                method: "GET".into(),
                path: "/api/server/backup".into(),
                query: Default::default(),
                headers: [("authorization".into(), format!("Bearer {key}"))]
                    .into_iter()
                    .collect(),
                body: vec![],
                peer: "192.0.2.10".into(),
            },
        );
        assert!(bak.status == 200 && bak.ctype == "application/x-tar" && bak.body.len() >= 1024);
        *hive.moved_to.lock().unwrap() = Some("http://hive-1.tail1234.ts.net".into());
        let moved = handle(
            &hive,
            Req {
                method: "POST".into(),
                path: "/api/node/hello".into(),
                query: Default::default(),
                headers: [("authorization".into(), format!("Bearer {key}"))]
                    .into_iter()
                    .collect(),
                body: br#"{"id":"m1","kind":"mac","name":"Mac","tools":[]}"#.to_vec(),
                peer: "127.0.0.1".into(),
            },
        );
        assert_eq!(
            (
                moved.status,
                serde_json::from_slice::<Value>(&moved.body).unwrap()["moved_to"].clone()
            ),
            (410, json!("http://hive-1.tail1234.ts.net"))
        );
        std::fs::remove_dir_all(state).ok();
    }
}

pub mod sessions {
    use crate::{args, db::now, hive::Hive};
    use serde_json::{json, Map, Value};
    use std::sync::Mutex;
    static INGEST: Mutex<()> = Mutex::new(());
    pub fn ingest(h: &Hive, b: &Value) -> Result<Value, String> {
        let _guard = INGEST.lock().unwrap();
        let name = b["session"].as_str().unwrap_or("");
        if !(name.starts_with("claude:") || name.starts_with("codex:")) || name.len() < 10 {
            return Err("Missing provider session identity".into());
        }
        let source = b["source"].as_str().ok_or("Missing transcript source")?;
        let events = b["events"].as_array().ok_or("Missing events")?;
        if events.len() > 500 {
            return Err("Too many events".into());
        }
        let agent = h.db.get(
            "select * from agents where kind='claude' and name=?",
            args!(name),
        );
        let aid=agent.as_ref().and_then(|a|a["id"].as_i64()).unwrap_or_else(|| h.db.run("insert into agents(kind,role,name,status,at,updated) values('claude','external',?,'idle',?,0)",args!(name,now())));
        let mut cursors: Map<String, Value> = agent
            .as_ref()
            .and_then(|a| a["cursors"].as_str())
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let mut high = cursors.get(source).and_then(|v| v.as_u64());
        // Transcripts are session activity, not owner-created work. Keep their history,
        // but attach it to a task only after the session explicitly saves one in Hive.
        let task=h.db.get("select t.id from tasks t where t.agent_id=? and coalesce(t.quote,'')!='Imported session' order by t.id desc limit 1",args!(aid))
        .and_then(|t|t["id"].as_i64()).unwrap_or(0);
        let mut writes = Vec::new();
        for e in events {
            let key = e["key"].as_u64().ok_or("Missing event offset")?;
            if high.is_some_and(|m| key <= m) {
                continue;
            }
            high = Some(key);
            let at =
                h.db.get(
                    "select cast((julianday(?)-2440587.5)*86400000 as integer) as at",
                    args!(e["timestamp"]),
                )
                .and_then(|r| r["at"].as_i64())
                .unwrap_or(0);
            let who = e["who"].as_str().unwrap_or("");
            let text = e["text"].as_str().unwrap_or("");
            if matches!(who, "owner" | "agent" | "tool" | "tool result") && !text.is_empty() {
                writes.push((
                    "insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,?,?)",
                    args!(at, aid, task, who, text).to_vec(),
                ));
            }
            let status = if e["status"] == "working" && at > now() - 120_000 {
                "working"
            } else {
                "idle"
            };
            writes.push((
                "update agents set status=?,updated=? where id=? and coalesce(updated,0)<=?",
                args!(status, at, aid, at).to_vec(),
            ));
            writes.push(("update tasks set status=?,updated=? where id=? and status in ('idle','working') and coalesce(updated,0)<=?",args!(status,at,task,at).to_vec()));
        }
        if let Some(m) = high {
            cursors.insert(source.to_string(), json!(m));
            writes.push((
                "update agents set cursors=? where id=?",
                args!(Value::Object(cursors).to_string(), aid).to_vec(),
            ));
        }
        h.db.batch(&writes)?;
        h.bump();
        Ok(json!({"ok":true,"agent":aid,"task":task}))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn imports_once_and_keeps_provider_sessions_separate() {
            let state = std::env::temp_dir().join(format!("hive-stream-{}", std::process::id()));
            std::fs::create_dir_all(&state).unwrap();
            let h = Hive::new(
                crate::db::Db::open(":memory:"),
                state.clone(),
                None,
                crate::hive::Engine::Codex {
                    cmd: String::new(),
                    env: vec![],
                },
                String::new(),
                String::new(),
            );
            let b = json!({"session":"claude:session-one","source":"one.jsonl","folder":"/work/project","events":[{"key":0,"timestamp":"2020-01-01T00:00:00Z","who":"agent","text":"First answer","status":"working"}]});
            let a = ingest(&h, &b).unwrap();
            ingest(&h, &b).unwrap();
            assert_eq!(h.db.all("select * from log", &[]).len(), 1);
            assert_eq!(
                h.db.get("select status from agents where id=?", args!(a["agent"]))
                    .unwrap()["status"],
                "idle"
            );
            let mut second = b.clone();
            second["session"] = json!("codex:session-two");
            let other = ingest(&h, &second).unwrap();
            assert_ne!(a["agent"], other["agent"]);
            assert_eq!(a["task"], 0);
            assert!(h.db.all("select * from tasks", &[]).is_empty());
            assert_eq!(
                h.db.all("select * from log where agent_id=?", args!(a["agent"]))
                    .len(),
                1
            );
            let tid=h.db.run("insert into tasks(title,quote,agent_id,status) values('Repair build','fix the build',?,'done')",args!(a["agent"]));
            let mut next = b.clone();
            next["events"][0]["key"] = json!(1);
            assert_eq!(ingest(&h, &next).unwrap()["task"], tid);
            assert_eq!(
                h.db.all("select * from log where task_id=?", args!(tid))
                    .len(),
                1
            );
            assert_eq!(
                h.db.get("select status from tasks where id=?", args!(tid))
                    .unwrap()["status"],
                "done"
            );
            std::fs::remove_dir_all(state).unwrap();
        }
    }
}

pub mod tools {
    use hive_protocol::{n, s, tool};
    use serde_json::{json, Value};

    fn memory_tool() -> Value {
        tool("memory", "Three-tier memory (profile, contacts, playbooks) with FTS5 BM25 search; never store passwords/cards here (use type_password). Actions: search, get, save_profile, save_contact, save_playbook (stable CSS/ARIA/URLs only), report_playbook, delete.",
        json!({ "action": s("search|get|save_profile|save_contact|save_playbook|report_playbook|delete"), "tier": s("profile|contact|playbook|''"),
            "query": s("BM25 query"), "key": s("profile key or contact filter"), "value": s("profile value"), "id": n("record id or 0"),
            "name": s("contact name"), "relation": s("relation"), "email": s("email"), "phone": s("phone"), "org": s("org"), "notes": s("notes"),
            "host": s("playbook host"), "title": s("playbook title"), "steps": s("verified steps/URLs"), "selectors": s("stable CSS/ARIA"), "ok": {"type":"boolean"} }),
        &["action"])
    }

    fn history_tool() -> Value {
        tool("history", "Search past owner requests, task outcomes, and owner follow-ups (10/page, newest first).",
        json!({ "query": s("literal text or ''"), "project": s("exact project slug or ''"), "before": n("cursor id or 0") }), &["query", "project", "before"])
    }

    pub fn orchestrator() -> Vec<Value> {
        vec![
            tool(
                "inspect",
                "Read compact JSON for one project, task, request, worker, or scoped rule set.",
                json!({ "kind": s("project|task|request|rules|worker"), "id": n("numeric id or 0"), "name": s("slug or scope prefix") }),
                &["kind", "id", "name"],
            ),
            history_tool(),
            memory_tool(),
        ]
    }

    pub fn worker(nodes: &[String]) -> Vec<Value> {
        let has = |k: &str| nodes.iter().any(|n| n == k);
        let mut t = vec![
        tool("handoff", "Structured handoff to another active task in the same project/request (max 2 hops).",
            json!({ "task": n("target task id"), "kind": s("artifact|fact|lock_release|question"), "text": s("payload") }), &["task", "kind", "text"]),
        tool("request_help", "Escalate to orchestrator for clarification, extra node capability, or follow-up task (max 2/task).",
            json!({ "kind": s("orchestrator|capability|propose_task"), "text": s("details"), "node": s("node kind when capability") }), &["kind", "text", "node"]),
        history_tool(), memory_tool(),
        tool("rule", "Save a standing owner instruction as a scoped rule.",
            json!({ "text": s("short rule"), "quote": s("owner's exact words"), "scope": s("project:|folder:|site:|app:|node: or ''") }), &["text", "quote", "scope"]),
    ];
        if nodes.is_empty() || has("vm") || has("browser") || has("mac") || has("windows") {
            t.push(tool("type_password", "Blind-type Tier 0 secret (`hive-cred list`). Logins: kind='login', site, username. Cards (ONE-WAY DOOR: confirm with owner first): kind='card', site=<label>, field='number'|'exp'|'cvv'|'zip'|'cardholder', confirmed=true.",
            json!({ "site": s("site or card label"), "username": s("login username or ''"), "tool": s("'' for VM, else browser_type|mac_input|windows_input"),
                "args": s("other tool args as JSON"), "kind": s("login|card"), "field": s("number|exp|cvv|zip|cardholder"), "confirmed": {"type":"boolean"} }),
            &["site", "username", "tool", "args"]));
        }
        if has("browser") {
            t.push(tool(
                "browser_devices",
                "List browser device IDs, names, and last contact times.",
                json!({}),
                &[],
            ));
            t.push(tool("page_code", "Attach CSS/JS to an active site rule so Hive's browser extension applies it on load.",
            json!({ "rule": n("rule id"), "css": s("CSS"), "js": s("JS") }), &["rule", "css", "js"]));
        }
        if has("hive") {
            t.push(tool(
                "lock",
                "Lock repo files before editing (released at turn end).",
                json!({ "files": {"type":"array","items":{"type":"string"}} }),
                &["files"],
            ));
            t.push(tool(
                "reinstall",
                "Run tests, build release, and restart Hive server from checkout.",
                json!({}),
                &[],
            ));
        }
        t
    }

    pub fn for_codex(t: &Value) -> Value {
        json!({"type":"function","name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]})
    }
    pub fn for_mcp(t: &Value) -> Value {
        json!({"name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]})
    }
}
