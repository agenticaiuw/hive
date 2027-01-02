//! Authenticated routes for `/api/sessions*`, `/api/nodes*`, `/api/node/*`, `/api/inbox`, `/api/device/*`, `/api/external/retry-wakes`, and `/api/vm/screen`.
use crate::{
    api::{
        auth::{ok_or, s, token},
        session_sync,
    },
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    ops,
    util::hash,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let res = match (m, parts) {
        ("POST", ["api", "external", "retry-wakes"]) => Res::json(&hive.retry_pending_external_wakes()),
        ("POST", ["api", "nodes", "power"]) => Res::json(&hive.handle_node_power(&s(&b["node"]), &s(&b["state"]))),
        ("GET", ["api", "sessions"]) => {
            let tid = req.q("task").parse::<i64>().unwrap_or(0);
            let aid = if tid > 0 {
                hive.db.get("select coalesce(agent_id,0) as a from tasks where id=?", args!(tid)).and_then(|r| r["a"].as_i64()).unwrap_or(0)
            } else if !req.q("session").trim().is_empty() {
                ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0)
            } else {
                0
            };
            let mut rows = ops::list_sessions_for(hive, tid, aid);
            hive.annotate_session_coordinators(&mut rows);
            session_sync::annotate_sessions(&mut rows);
            Res::json(&json!(rows))
        }
        ("POST", ["api", "sessions", sid, "transfer"]) => session_sync::handle_transfer(hive, sid, b),
        ("POST", ["api", "sessions"]) => {
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() {
                if let Some(cached) = hive.dedup_sent_get(&format!("sess:{cmid}")) { return Some(Res::json(&cached)); }
            }
            ok_or(hive.start_direct_session(b).inspect(|out| {
                crate::hive::catchup_view::clear_draft(hive, "chat:new");
                let folder = s(&b["folder"]);
                if !folder.trim().is_empty() { crate::hive::catchup_view::clear_draft(hive, &format!("folder:{}", folder.trim())); }
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("sess:{cmid}"), out.clone()); }
            }), 400)
        }
        ("PUT", ["api", "nodes", node, "name"]) => {
            let name = b["name"].as_str().unwrap_or("").trim();
            if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
                return Some(Res::err(400, "Use 1-64 characters."));
            }
            match hive.db.get("update nodes set display_name=? where id=? returning id, display_name as name", args!(name, node)) {
                Some(r) => { hive.bump(); Res::json(&r) }
                None => Res::err(404, "Device not found"),
            }
        }
        ("DELETE", ["api", "nodes", node]) => {
            hive.db.run("delete from tokens where node=? or node_id=?", args!(node, node));
            hive.db.run("delete from nodes where id=?", args!(node));
            hive.bump();
            Res::json(&json!({"ok":true}))
        }
        ("GET", ["api", "vm", "screen"]) => match crate::vm::screen() {
            Some(png) => Res::new(200, "image/png", png),
            None => Res::err(404, "VM screen not running."),
        },
        ("POST", ["api", "node", "hello"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() {
                return Some(Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()));
            }
            let nid = s(&b["id"]);
            let kind = s(&b["kind"]);
            let mac_reconnected = kind == "mac" && !hive.db.all("select id,kind,name,seen,tools from nodes where kind='mac' order by seen desc limit 4", &[]).iter().any(crate::hive::node_online);
            hive.db.run("delete from nodes where kind=? and name=? and id!=? and display_name is null and seen < ?", args!(kind.clone(), s(&b["name"]), nid.clone(), now() - 3_600_000));
            let mut nmeta = serde_json::Map::new();
            let (eng, plat) = (s(&b["engine"]), s(&b["platform"]));
            if !eng.trim().is_empty() { nmeta.insert("engine".into(), json!(eng)); }
            if !plat.trim().is_empty() { nmeta.insert("platform".into(), json!(plat)); }
            if !b["locks"].is_null() { nmeta.insert("locks".into(), b["locks"].clone()); }
            if b["vitals"].is_object() { nmeta.insert("vitals".into(), b["vitals"].clone()); }
            let phone_live = nid != crate::hive::PHONE_ID || hive_protocol::phone::connected();
            let seen_at = if phone_live { now() } else { 0 };
            let mut auto_woke_mac = false;
            let explicit_pw = s(&b["power"]).trim().to_ascii_lowercase();
            if !explicit_pw.is_empty() {
                nmeta.insert("power".into(), json!(explicit_pw.clone()));
                nmeta.insert("power_at".into(), json!(seen_at));
                auto_woke_mac = kind.eq_ignore_ascii_case("mac") && explicit_pw == "awake";
            } else if seen_at > 0 {
                if let Some(ex_meta) = hive.db.get("select meta from nodes where id=?", args!(nid.clone())).and_then(|r| serde_json::from_str::<Value>(&s(&r["meta"])).ok()) {
                    let cur_pw = s(&ex_meta["power"]).trim().to_ascii_lowercase();
                    if matches!(cur_pw.as_str(), "sleeping" | "offline") {
                        let pw_at = ex_meta["power_at"].as_i64().unwrap_or(0);
                        let clamshell = b["vitals"]["clamshell_closed"].as_bool().or_else(|| ex_meta["vitals"]["clamshell_closed"].as_bool()).unwrap_or(false);
                        let vitals_after = b["vitals"]["collected_at"].as_i64().is_some_and(|c| c >= pw_at.saturating_add(15_000));
                        let grace_ok = pw_at <= 0 || seen_at >= pw_at.saturating_add(30_000);
                        if !clamshell && (grace_ok || vitals_after) {
                            nmeta.insert("power".into(), json!("awake"));
                            nmeta.insert("power_at".into(), json!(seen_at));
                            auto_woke_mac = kind.eq_ignore_ascii_case("mac");
                        }
                    }
                }
            }
            hive.db.run(
                "insert into nodes(id,kind,name,notes,tools,seen,version,meta) values(?,?,?,?,?,?,?,?) on conflict(id) do update set kind=excluded.kind,name=excluded.name,notes=excluded.notes,tools=excluded.tools,seen=case when excluded.seen>0 then excluded.seen else nodes.seen end,version=excluded.version,meta=json_patch(case when json_valid(nodes.meta) and json_type(nodes.meta)='object' then nodes.meta else '{}' end, excluded.meta)",
                args!(nid.clone(), kind.clone(), s(&b["name"]), s(&b["notes"]), b["tools"].clone(), seen_at, s(&b["version"]), Value::Object(nmeta).to_string()),
            );
            let (th, label) = (hash(&token(req)), format!("{}:{}", kind, s(&b["name"])));
            if hive.db.get("select 1 from tokens where hash=? and node=?", args!(th.clone(), label)).is_some() {
                hive.db.run("update tokens set node_id='' where node_id=? and hash!=?", args!(nid.clone(), th.clone()));
                hive.db.run("update tokens set node_id=? where hash=?", args!(nid, th));
            }
            if auto_woke_mac { let _ = hive.restore_mac_tasks_on_wake(); }
            #[cfg(not(test))]
            if mac_reconnected { let h = hive.clone(); std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_secs(2)); let _ = h.retry_pending_external_wakes(); }); }
            #[cfg(test)] let _ = mac_reconnected;
            hive.bump();
            Res::json(&json!({"ok":true,"version":hive_protocol::DEVICES}))
        }
        ("GET", ["api", "node", "next"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() {
                return Some(Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()));
            }
            let nid = req.q("id").to_string();
            const NODE_NEXT_SEEN_SQL: &str = "update nodes set seen=?1, meta=case when json_valid(meta) and json_type(meta)='object' and lower(coalesce(json_extract(meta,'$.power'),'')) in ('sleeping','offline') and coalesce(json_extract(meta,'$.vitals.clamshell_closed'),0)!=1 and cast(coalesce(json_extract(meta,'$.power_at'),0) as integer)>0 and ?1>=cast(coalesce(json_extract(meta,'$.power_at'),0) as integer)+45000 then json_set(meta,'$.power','awake','$.power_at',?1) else meta end where id=?2";
            if nid != crate::hive::PHONE_ID || hive_protocol::phone::connected() {
                hive.db.run(NODE_NEXT_SEEN_SQL, args!(now(), nid.clone()));
            }
            let call = hive.wait_until(25_000, || {
                if hive.moved_to.lock().unwrap().is_some() { return Some(json!({"_moved":true})); }
                let c = hive.db.get("select c.id,c.tool,c.args,t.id as task,t.title from calls c left join agents a on a.id=c.agent_id left join tasks t on t.id=coalesce((select at.id from tasks at where at.agent_id=c.agent_id and at.status in ('working','open','needs') order by case at.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, at.id desc limit 1), (select at.id from tasks at where at.id=a.task_id and at.status not in ('done','dropped'))) where c.node=? and c.status='queued' order by c.id limit 1", args!(nid))?;
                hive.db.run("update calls set status='sent', args='{}' where id=?", args!(c["id"].clone()));
                Some(c)
            });
            if call.as_ref().is_some_and(|c| c["_moved"] == true) {
                return Some(Res::new(410, "application/json", json!({"error":"Moved","moved_to":hive.moved_to.lock().unwrap().clone().unwrap_or_else(|| "auto".into())}).to_string()));
            }
            if nid != crate::hive::PHONE_ID || hive_protocol::phone::connected() {
                hive.db.run(NODE_NEXT_SEEN_SQL, args!(now(), nid.clone()));
            }
            match call {
                Some(c) => {
                    let (mut a, tool) = (serde_json::from_str::<Value>(&s(&c["args"])).unwrap_or(json!({})), s(&c["tool"]));
                    if tool.ends_with("_take_over") { a["task"] = json!({"id":c["task"],"title":c["title"]}); }
                    if matches!(tool.as_str(), "browser_type_password" | "mac_type_password" | "windows_type_password") {
                        let auth = hive.db.get("select 1 from tokens where node_id=? and hash=?", args!(nid, hash(&token(req)))).is_some();
                        let sec = if !auth { Err("Device token not bound to node.".into()) }
                            else if s(&a["kind"]) == "card" { crate::cred::pick_card(&s(&a["site"]), &s(&a["field"])) }
                            else { crate::cred::pick(&s(&a["site"]), &s(&a["username"])).and_then(|l| l["password"].as_str().map(String::from).ok_or_else(|| "No saved password".into())) };
                        match sec { Ok(v) => a["password"] = json!(v), Err(e) => a["credential_error"] = json!(e) }
                    }
                    Res::json(&json!({"id":c["id"],"tool":c["tool"],"args":a}))
                }
                None => Res::new(204, "application/json", ""),
            }
        }
        ("POST", ["api", "node", "result"]) => {
            hive.db.run("update calls set status='done', args='{}', result=? where id=?", args!(b["result"].to_string(), b["id"].as_i64().unwrap_or(0)));
            hive.bump();
            Res::json(&json!({"ok":true}))
        }
        ("GET", ["api", "inbox"]) => session_sync::handle_inbox(hive, req),
        ("GET", ["api", "device", "tools"]) => Res::json(&hive.device_tools()),
        ("POST", ["api", "device", "call"]) => {
            let hint = b["task"].as_i64().or_else(|| b["task_id"].as_i64()).unwrap_or(0);
            if hint > 0 { hive.note_device_task_hint(&s(&b["session"]), &s(&b["tool"]), hint); }
            let call_key = b["_call_key"].as_str().or_else(|| b["call_key"].as_str()).unwrap_or("");
            match hive.call_device_tool_with_key(&s(&b["tool"]), &b["args"], &s(&b["session"]), call_key) {
                Ok((text, images)) => Res::json(&json!({"ok": true, "text": text, "images": images})),
                Err(e) => Res::err(if e.starts_with("Fenced ") { 409 } else { 400 }, &e),
            }
        }
        ("POST", ["api", "device", "cancel"]) => {
            let cancelled = hive.cancel_device_call(&s(&b["call_key"]));
            Res::json(&json!({"ok": true, "cancelled": cancelled}))
        }
        _ => return None,
    };
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    #[test]
    fn node_next_returns_call_args_and_clears_calls_args_immediately_on_sent() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now();
        let big = "Z".repeat(20_000);
        hive.db.run("insert into nodes(id,kind,name,seen) values('mac-next','mac','Mac',?)", args!(ts));
        let cid = hive.db.run("insert into calls(node,tool,args,status,agent_id,at) values('mac-next','mac_put_file',?,'queued',0,?)", args!(json!({"path":"/tmp/f","content":big}).to_string(), ts));
        let req = Req { method: "GET".into(), path: "/api/node/next".into(), query: [("id".into(), "mac-next".into())].into(), headers: Default::default(), body: vec![], peer: "127.0.0.1".into() };
        let res = handle(&hive, &req, "GET", &["api", "node", "next"], &Value::Null).unwrap();
        assert_eq!(res.status, 200);
        let body: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!(s(&body["args"]["content"]), big);
        let row = hive.db.get("select status, args from calls where id=?", args!(cid)).unwrap();
        assert_eq!((s(&row["status"]).as_str(), s(&row["args"]).as_str()), ("sent", "{}"));
    }
}
