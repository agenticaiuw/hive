//! Auto-ranked, inline-editable interactive HTML Knowledge Base + Always-On System Services view.
use crate::{db::manager, hive::Hive, memory, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

fn goal_terms(hive: &Hive) -> Vec<String> {
    hive.db.all("select title, scope from objects where kind='life_goal' and status not in ('deleted','archived') limit 24", &[])
        .into_iter().flat_map(|r| format!("{} {}", s(&r["title"]), s(&r["scope"])).split(|c: char| !c.is_ascii_alphanumeric()).map(|w| w.to_ascii_lowercase()).filter(|w| w.len() >= 4).collect::<Vec<_>>()).collect()
}

fn rank_score(blob: &str, acks: i64, exposures: i64, pinned: bool, hidden: bool, gterms: &[String]) -> i64 {
    if hidden { return -1000; }
    let low = blob.to_ascii_lowercase();
    let ghit = gterms.iter().filter(|t| low.contains(t.as_str())).take(3).count() as i64;
    (if pinned { 1000 } else { 0 }) + acks * 40 + exposures.min(10) * 2 + ghit * 15
}

fn human_val(v: &Value, depth: u8) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(x) => x.trim().into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(arr) => arr.iter().filter_map(|x| { let t = human_val(x, depth + 1); (!t.is_empty()).then_some(t) }).take(6).collect::<Vec<_>>().join(", "),
        Value::Object(map) => {
            if depth > 2 { return String::new(); }
            map.iter().filter(|(k, _)| !k.starts_with('_')).filter_map(|(k, val)| {
                let t = human_val(val, depth + 1);
                (!t.is_empty()).then(|| format!("{}: {t}", k.replace('_', " ")))
            }).take(6).collect::<Vec<_>>().join(" · ")
        }
    }
}

pub fn snapshot(hive: &Hive) -> Value {
    let gterms = goal_terms(hive);
    let inf_map = crate::db::catchup_view::memory_influences_map(hive);
    let mut contacts = Vec::new();
    let mut profiles = Vec::new();
    let mut playbooks = Vec::new();
    for r in hive.db.all("select * from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by updated desc limit 500", &[]) {
        let tier = s(&r["tier"]);
        let m: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        let (id, acks, exps, pin, hid) = (r["id"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0), r["exposures"].as_i64().unwrap_or(0), m["pinned"] == true, m["hidden"] == true);
        let blob = format!("{} {} {} {}", s(&r["key"]), s(&r["title"]), s(&r["value"]), s(&m["org"]));
        let score = rank_score(&blob, acks, exps, pin, hid, &gterms);
        let item = json!({
            "id": id, "kind": tier, "tier": tier, "key": s(&r["key"]), "title": s(&r["title"]), "value": s(&r["value"]),
            "category": s(&m["category"]), "org": s(&m["org"]), "email": s(&m["email"]), "phone": s(&m["phone"]),
            "selectors": s(&m["selectors"]), "acks": acks, "exposures": exps, "pinned": pin, "hidden": hid,
            "score": score, "updated": r["updated"], "origin": m["_origin"],
            "influences": inf_map.get(&id).cloned().unwrap_or_default()
        });
        match tier.as_str() { "contact" => contacts.push(item), "playbook" => playbooks.push(item), _ => profiles.push(item) }
    }
    let sort_by_score = |v: &mut Vec<Value>| v.sort_by(|a, b| b["score"].as_i64().cmp(&a["score"].as_i64()).then_with(|| b["updated"].as_i64().cmp(&a["updated"].as_i64())));
    sort_by_score(&mut contacts); sort_by_score(&mut profiles); sort_by_score(&mut playbooks);
    let mut defaults: Vec<Value> = hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where kind='action_default' and status not in ('deleted','archived') order by updated desc limit 200", &[])
        .into_iter().map(|r| {
            let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
            let (pin, hid) = (d["_pinned"] == true, d["_hidden"] == true);
            let score = rank_score(&format!("{} {} {}", s(&r["title"]), s(&r["scope"]), s(&r["data_json"])), d["evidence_count"].as_i64().unwrap_or(0).min(5), 0, pin, hid, &gterms);
            let summary_text = [human_val(&d["items_or_params"], 0), human_val(&d["summary"], 0), human_val(&d, 0)].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
            json!({"id":r["id"],"scope":r["scope"],"title":r["title"],"data":d,"summary_text":summary_text,"pinned":pin,"hidden":hid,"score":score,"updated":r["updated"]})
        }).collect();
    sort_by_score(&mut defaults);
    let hidden_kinds = "('action_default','hive_event','ui_drafts','manager_status','approval_allow','index_life_config','life_planner_config','hive_config','compiled_brief')";
    let object_kinds: Vec<Value> = hive.db.all(&format!("select kind, count(*) as count from objects where status not in ('deleted','archived') and kind not in {hidden_kinds} group by kind order by count desc, kind asc"), &[]);
    let total_objects: i64 = object_kinds.iter().filter_map(|r| r["count"].as_i64()).sum();
    let map_obj = |r: Value| {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let summary_text = [human_val(&d["summary"], 0), human_val(&d["rationale"], 0), human_val(&d["text"], 0), human_val(&d["items_or_params"], 0), human_val(&d, 0)].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
        json!({"id":r["id"],"kind":r["kind"],"scope":r["scope"],"status":r["status"],"title":r["title"],"summary_text":short(&summary_text,220),"data":d,"origin":d["_origin"],"updated":r["updated"]})
    };
    let mut objects: Vec<Value> = hive.db.all(&format!("select id, kind, scope, status, title, data_json, updated from objects where status not in ('deleted','archived') and kind!='transcript' and kind not in {hidden_kinds} order by updated desc, id desc limit 260"), &[]).into_iter().map(&map_obj).collect();
    objects.extend(hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where status not in ('deleted','archived') and kind='transcript' order by updated desc, id desc limit 40", &[]).into_iter().map(&map_obj));
    let health = manager::health_report(hive);
    let brief = json!({"personal": crate::db::brief::compile_context_brief(hive, "", "", None), "workspace": crate::db::brief::compile_context_brief(hive, "/workspace", "", None)});
    json!({
        "summary": {
            "total_contacts": contacts.len(), "total_defaults": defaults.len(),
            "total_profiles": profiles.len(), "playbooks": playbooks.len(),
            "total_objects": total_objects,
            "open_decisions": health["open_decisions"].as_array().map(Vec::len).unwrap_or(0)
        },
        "contacts": contacts, "defaults": defaults, "profiles": profiles, "playbooks": playbooks,
        "objects": objects, "object_kinds": object_kinds,
        "always_on": health["always_on_agents"], "decisions": health["open_decisions"], "archived": health["archived"], "brief": brief,
        "tools": tool_telemetry(hive, ""),
    })
}

pub fn tool_telemetry(hive: &Hive, filter_tool: &str) -> Value {
    let ft = filter_tool.trim().to_ascii_lowercase();
    let mut by_tool: std::collections::HashMap<String, (i64, i64, i64, std::collections::HashSet<i64>, Vec<Value>)> = std::collections::HashMap::new();
    let mut record = |name: String, failed: bool, at: i64, tid: i64, lid: i64, title: String, summary: String| {
        let key = name.trim().to_string();
        if key.is_empty() || (!ft.is_empty() && !key.to_ascii_lowercase().contains(&ft)) { return; }
        let e = by_tool.entry(key).or_insert_with(|| (0, 0, 0, std::collections::HashSet::new(), Vec::new()));
        e.0 += 1;
        if failed { e.1 += 1; }
        if at > e.2 { e.2 = at; }
        if tid > 0 { e.3.insert(tid); }
        if e.4.len() < 12 && (tid > 0 || !summary.is_empty()) {
            e.4.push(json!({"at": at, "task_id": tid, "log_id": lid, "session_title": title, "summary": short(&summary, 160)}));
        }
    };
    for r in hive.db.all("select c.tool, c.status, c.at, coalesce(t.id,0) as tid, coalesce(t.title,'') as title, substr(coalesce(c.args,''),1,160) as args from calls c left join tasks t on t.agent_id=c.agent_id and c.agent_id>0 order by c.id desc limit 1500", &[]) {
        record(s(&r["tool"]), s(&r["status"]) == "failed", r["at"].as_i64().unwrap_or(0), r["tid"].as_i64().unwrap_or(0), 0, s(&r["title"]), s(&r["args"]));
    }
    for r in hive.db.all("select l.id as lid, l.at, l.task_id, l.text, coalesce(t.title,'') as title from log l left join tasks t on t.id=l.task_id where l.who='tool-item' order by l.id desc limit 2000", &[]) {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let name = { let a = s(&v["tool"]); if !a.is_empty() { a } else { let b = s(&v["command"]); if !b.is_empty() { b } else { s(&v["type"]) } } };
        if name.is_empty() { continue; }
        let sum = if let Some(args) = v["arguments"].as_object() {
            args.iter().take(2).map(|(k, val)| format!("{k}={}", short(val.to_string().trim_matches('"'), 48))).collect::<Vec<_>>().join(", ")
        } else { short(&s(&v["command"]), 120) };
        record(name, s(&v["status"]) == "failed", r["at"].as_i64().unwrap_or(0), r["task_id"].as_i64().unwrap_or(0), r["lid"].as_i64().unwrap_or(0), s(&r["title"]), sum);
    }
    let mut tools: Vec<Value> = by_tool.into_iter().map(|(name, (calls, failed, last_used, sess, scenarios))| {
        json!({"name": name, "calls": calls, "failed": failed, "sessions": sess.len(), "last_used": last_used, "scenarios": scenarios})
    }).collect();
    tools.sort_by(|a, b| b["calls"].as_i64().unwrap_or(0).cmp(&a["calls"].as_i64().unwrap_or(0)).then_with(|| a["name"].as_str().cmp(&b["name"].as_str())));
    tools.truncate(40);
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let dep_tasks = hive.db.all("select id, title, status, depends_on, depends_on_json, updated from tasks where coalesce(depends_on,0)>0 or length(trim(coalesce(depends_on_json,'')))>2 order by updated desc limit 20", &[]);
    json!({
        "tools": tools,
        "summary": {
            "total_tasks": cnt("select count(*) as n from tasks where coalesce(quote,'')!='Imported session'"),
            "dependent_tasks": cnt("select count(*) as n from tasks where coalesce(depends_on,0)>0 or length(trim(coalesce(depends_on_json,'')))>2"),
            "rules_created": cnt("select count(*) as n from rules where code is null or code=''"),
            "rules_acked": cnt("select count(*) as n from rules where active=1 and coalesce(acks,0)>0"),
        },
        "dependent_tasks": dep_tasks,
    })
}

pub fn handle_action(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let kind = s(&body["kind"]);
    let mut res = match kind.trim() {
        "edit_memory" => memory::update_entry(&hive.db, body["id"].as_i64().unwrap_or(0), body)?,
        "pin" => {
            if body["obj"] == true {
                let id = body["id"].as_i64().unwrap_or(0);
                let row = hive.db.get("select data_json from objects where id=?", args!(id)).ok_or("Object not found.")?;
                let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
                let p = body["pinned"] == true;
                d["_pinned"] = json!(p); if p { d["_hidden"] = json!(false); }
                ops::update_object(hive, id, &json!({"data": d}))?;
                json!({"ok": true})
            } else { memory::update_entry(&hive.db, body["id"].as_i64().unwrap_or(0), &json!({"pinned": body["pinned"] == true}))? }
        }
        "hide" => {
            if body["obj"] == true {
                let id = body["id"].as_i64().unwrap_or(0);
                let row = hive.db.get("select data_json from objects where id=?", args!(id)).ok_or("Object not found.")?;
                let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
                let h = body["hidden"] == true;
                d["_hidden"] = json!(h); if h { d["_pinned"] = json!(false); }
                ops::update_object(hive, id, &json!({"data": d}))?;
                json!({"ok": true})
            } else { memory::update_entry(&hive.db, body["id"].as_i64().unwrap_or(0), &json!({"hidden": body["hidden"] == true}))? }
        }
        "edit_default" => {
            let id = body["id"].as_i64().unwrap_or(0);
            let row = hive.db.get("select data_json, title, scope from objects where id=?", args!(id)).ok_or("Default not found.")?;
            let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
            if let Some(v) = body["summary"].as_str() {
                if d["items_or_params"].is_object() || d["items_or_params"].is_array() { d["summary"] = json!(short(v.trim(), 500)); }
                else { d["items_or_params"] = json!(short(v.trim(), 500)); }
            }
            if let Some(v) = body["platform"].as_str() { d["platform"] = json!(v.trim()); }
            let title = { let t = s(&body["title"]); if t.trim().is_empty() { s(&row["title"]) } else { t.trim().into() } };
            ops::update_object(hive, id, &json!({"title": title, "scope": if s(&body["scope"]).is_empty() { s(&row["scope"]) } else { s(&body["scope"]) }, "data": d}))?;
            json!({"ok": true})
        }
        "merge_contacts" => memory::merge_contacts(&hive.db, body["keep_id"].as_i64().unwrap_or(0), body["drop_id"].as_i64().unwrap_or(0))?,
        "archive_memory" => memory::archive_row(&hive.db, body["id"].as_i64().unwrap_or(0), 0, "owner archived")?,
        "archive_object" => {
            let oid = body["id"].as_i64().unwrap_or(0);
            if oid <= 0 { return Err("Give a valid object id.".into()); }
            hive.db.run("update objects set status='archived', updated=? where id=?", args!(crate::db::now(), oid));
            json!({"ok": true})
        }
        "restore" => manager::restore_item(hive, &s(&body["item_kind"]), body["id"].as_i64().unwrap_or(0))?,
        "resolve_decision" => manager::resolve_decision(hive, body["id"].as_i64().unwrap_or(0), &s(&body["choice"]))?,
        "consolidate" => manager::run_manager_cycle(hive),
        "toggle_index_life" => manager::save_index_life_config(hive, &json!({"enabled": body["enabled"] == true}))?,
        "save_brief" => crate::db::brief::save_config_or_override(hive, &json!({"mode": s(&body["mode"]), "brief_text": s(&body["brief_text"])}))?,
        "reset_brief" => crate::db::brief::save_config_or_override(hive, &json!({"mode": s(&body["mode"]), "reset": true}))?,
        other => return Err(format!("Unknown knowledge action '{other}'.")),
    };
    hive.bump();
    if let Some(o) = res.as_object_mut() { o.insert("snapshot".into(), snapshot(hive)); }
    Ok(res)
}

const KB_HTML: &str = include_str!("../../../product-design/web/knowledge.html");

pub fn render_html(snap: &Value, initial_tab: &str) -> String {
    let tab = match initial_tab.trim() {
        "people" | "defaults" | "prefs" | "playbooks" | "data" | "brief" | "agents" => initial_tab.trim(),
        _ => "overview",
    };
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    KB_HTML.replace("/*kb*/{}", &init).replace("/*kb_tab*/", tab)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn contact_dedup_org_canonicalization_kb_view_inline_edit_and_always_on_manager() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        memory::save_contact(&hive.db, &json!({"name":"Sister (Alex Chen)","relation":"Younger Sister","email":"alex@example.com","phone":"+1 555-010-2030","org":"Chen Family","notes":"Primary channel: Messaging"})).unwrap();
        memory::save_contact(&hive.db, &json!({"name":"Alex Chen","email":"alex@example.com","org":"Chen Family (North District)","notes":"Short stub"})).unwrap();
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Dad (Sam)','Father','Chat',?,1)", args!(json!({"phone":"+15550109988","org":"Chen Family (North District)"}).to_string()));
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Sam','Father','Calls',?,1)", args!(json!({"phone":"555-010-9988","org":"Chen Family"}).to_string()));
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Mom (Lin)','Mother','Calls',?,1)", args!(json!({"org":"Chen Family (North District)"}).to_string()));
        memory::save_contact(&hive.db, &json!({"name":"Random Call","relation":"Call contact","notes":"FaceTime contact · Outgoing audio call."})).unwrap();
        ops::put_object(&hive, &json!({"kind":"action_default","scope":"travel","title":"Flight Defaults","data":{"items_or_params":{"airline":"EVA Air","seat":"window"},"platform":"Web"}})).unwrap();
        let opp_id = ops::put_object(&hive, &json!({"kind":"opportunity","scope":"travel","title":"Book winter return flight","data":{"rationale":"Prices rising"}})).unwrap()["id"].as_i64().unwrap();
        let _ = ops::put_object(&hive, &json!({"kind":"person_profile","scope":"owner","title":"Owner Profile","data":{"summary":"Systems engineer"}})).unwrap();
        let cyc = manager::run_manager_cycle(&hive);
        assert_eq!(cyc["hygiene"]["contacts_merged"].as_u64(), Some(1));
        assert!(cyc["hygiene"]["orgs_unified"].as_u64().unwrap_or(0) >= 1);
        let snap = snapshot(&hive);
        assert_eq!(snap["contacts"].as_array().unwrap().len(), 4);
        assert!(snap["objects"].as_array().unwrap().iter().any(|o| o["kind"] == "opportunity" && o["title"] == "Book winter return flight"));
        assert!(snap["object_kinds"].as_array().unwrap().iter().any(|k| k["kind"] == "person_profile"));
        let cm = snap["always_on"].as_array().unwrap().iter().find(|a| a["id"] == "consolidation_manager").unwrap();
        assert!(cm["history"][0]["changes"].as_array().is_some_and(|c| c.iter().any(|x| x["kind"] == "opportunity")));
        let arch = handle_action(&hive, &json!({"kind":"archive_object","id":opp_id})).unwrap();
        assert!(!arch["snapshot"]["objects"].as_array().unwrap().iter().any(|o| o["id"] == opp_id));
        let sync_prompt = hive_protocol::rules::personal_audit_prompt(&json!({"mode":"sync","since_ms":1000}));
        assert!(sync_prompt.contains("NEVER list active coding sessions") && sync_prompt.contains("ONE single missing data source"));
        let def = snap["defaults"].as_array().unwrap().iter().find(|d| s(&d["title"]) == "Flight Defaults").unwrap();
        assert!(s(&def["summary_text"]).contains("EVA Air") && !s(&def["summary_text"]).contains("[object Object]"));
        let sis = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["email"]) == "alex@example.com").unwrap();
        let rand = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["key"]) == "Random Call").unwrap();
        assert_eq!(s(&sis["org"]), "Chen Family");
        let sid = sis["id"].as_i64().unwrap();
        let _ = handle_action(&hive, &json!({"kind":"pin","obj":false,"id":sid,"pinned":true})).unwrap();
        let ed = handle_action(&hive, &json!({"kind":"edit_memory","id":sid,"org":"Chen Family","value":"Primary channel: Messaging + Email"})).unwrap();
        let sis2 = ed["snapshot"]["contacts"].as_array().unwrap().iter().find(|c| c["id"] == sid).unwrap();
        assert!(sis2["score"].as_i64().unwrap_or(0) > rand["score"].as_i64().unwrap_or(0));
        assert!(s(&sis2["value"]).contains("Email"));
        assert!(ed["snapshot"]["always_on"].as_array().unwrap().iter().any(|a| a["id"] == "consolidation_manager" && a["last_run_at"].as_i64().unwrap_or(0) > 0));
        let html = render_html(&ed["snapshot"], "overview");
        assert!(html.contains("Always-On") && html.contains("All Data") && html.contains("Merge") && html.contains("EVA Air") && html.contains("renderObj") && html.contains("kb-amt") && !html.contains("[object Object]") && html.contains("tab='overview'"));
        assert!(render_html(&ed["snapshot"], "agents").contains("tab='agents'"));
        assert!(render_html(&ed["snapshot"], "data").contains("tab='data'"));
    }
}
