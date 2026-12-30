//! Auto-ranked, inline-editable interactive HTML Knowledge Base + Always-On System Services view.
use crate::{args, hive::{manager, Hive}, memory, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

fn goal_terms(hive: &Hive) -> Vec<String> {
    hive.db.all("select title, scope from objects where kind='life_goal' and status not in ('deleted','archived') limit 24", &[])
        .into_iter().flat_map(|r| format!("{} {}", s(&r["title"]), s(&r["scope"])).split(|c: char| !c.is_ascii_alphanumeric()).map(|w| w.to_ascii_lowercase()).filter(|w| w.len() >= 4).collect::<Vec<_>>()).collect()
}

fn contact_closeness_bonus(key: &str, title: &str, org: &str, value: &str) -> i64 {
    let kt = format!("{key} {title}").to_ascii_lowercase();
    let head = format!("{kt} {org}").to_ascii_lowercase();
    let kt_words: std::collections::HashSet<&str> = kt.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let words: std::collections::HashSet<&str> = head.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has_kt_w = |terms: &[&str]| terms.iter().any(|t| kt_words.contains(t));
    let has_w = |terms: &[&str]| terms.iter().any(|t| words.contains(t));
    let has_kt_p = |terms: &[&str]| terms.iter().any(|t| kt.contains(t));
    let has_p = |terms: &[&str]| terms.iter().any(|t| head.contains(t));
    let org_low = org.trim().to_ascii_lowercase();
    let org_words: std::collections::HashSet<&str> = org_low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let is_corp_org = ["ventures","insurance","capital","foundation","clinic","health","medicine","medical","office","group","llc","inc","corp","bank","partners","services","care","center"]
        .iter().any(|t| org_words.contains(t));
    let is_family_org = !is_corp_org && (org_low == "family" || org_low.ends_with(" family") || org_low.contains("家人"));
    let is_fam_friend = head.contains("family friend");
    let imm_w = ["father","mother","dad","mom","parent","parents","brother","sister","sibling","spouse","wife","husband","girlfriend","boyfriend"];
    let imm_cjk = ["爸爸","媽媽","妈妈","爸","媽","妈","哥","弟","姐","妹","家人"];
    let ext_w = ["grandmother","grandfather","grandma","grandpa","grandparent","aunt","uncle","cousin"];
    let ext_cjk = ["阿嬤","阿公","奶奶","爺爺","爷爷","外婆","外公","姑姑","叔叔","阿姨","舅舅"];
    let is_imm = has_kt_w(&imm_w) || has_kt_p(&imm_cjk) || (!is_fam_friend && (kt_words.contains("family") || is_family_org));
    let is_ext = has_kt_w(&ext_w) || has_kt_p(&ext_cjk);
    let is_close = is_fam_friend || has_p(&["best friend","close friend","close peer","co-founder"]) || has_w(&["roommate","cofounder","teammate","partner"]);
    let is_core = has_p(&["team lead","vice president","head of"]) || has_w(&["advisor","mentor","manager","lead"]);
    let is_prof = has_w(&["professor","director","instructor"]);
    let base = if is_imm { 640 } else if is_ext { 460 } else if is_close { 220 } else if is_core { 120 } else if is_prof { 50 } else { 0 };
    base + if !value.trim().is_empty() && base > 0 { 10 } else { 0 }
}

fn rank_score(blob: &str, acks: i64, exposures: i64, pinned: bool, hidden: bool, gterms: &[String]) -> i64 {
    if hidden { return -1000; }
    let low = blob.to_ascii_lowercase();
    let ghit = gterms.iter().filter(|t| low.contains(t.as_str())).take(3).count() as i64;
    (if pinned { 1000 } else { 0 }) + acks * 40 + exposures.min(10) * 2 + ghit * 15
}

fn is_machine_key(k: &str) -> bool {
    k.starts_with('_') || matches!(k, "id"|"at"|"ts"|"timestamp"|"updated"|"created"|"events"|"raw"|"hash"|"rev"|"token"|"version"|"external_id"|"task_id"|"log_id")
        || k.ends_with("_at") || k.ends_with("_ms") || k.ends_with("_id") || k.ends_with("_ids") || k.ends_with("_json")
}

fn clean_preview(v: &Value, depth: u8) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => if n.as_i64().is_some_and(|x| x >= 1_000_000_000) { String::new() } else { n.to_string() },
        Value::String(x) => {
            let t = x.trim();
            if t.is_empty() || (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) || ((10..=13).contains(&t.len()) && t.starts_with('1') && t.chars().all(|c| c.is_ascii_digit())) { String::new() } else { t.into() }
        }
        Value::Array(arr) => {
            if arr.is_empty() { return String::new(); }
            if arr[0].is_object() {
                let names: Vec<String> = arr.iter().filter_map(|o| ["title","name","restaurant","merchant","item","kind","summary"].iter().find_map(|k| { let t = clean_preview(&o[*k], depth + 1); (!t.is_empty()).then_some(t) })).take(3).collect();
                return if !names.is_empty() { names.join(", ") } else if depth == 0 { format!("{} entries", arr.len()) } else { String::new() };
            }
            arr.iter().filter_map(|x| { let t = clean_preview(x, depth + 1); (!t.is_empty()).then_some(t) }).take(4).collect::<Vec<_>>().join(", ")
        }
        Value::Object(map) => {
            if depth > 1 { return String::new(); }
            for k in ["summary","rationale","why_now","description","text","notes","value","restaurant","merchant","airline","provider","entity","platform"] {
                if let Some(val) = map.get(k) { let t = clean_preview(val, depth + 1); if !t.is_empty() { return t; } }
            }
            let bits: Vec<String> = map.iter().filter(|(k, _)| !is_machine_key(k)).filter_map(|(_, val)| { let t = clean_preview(val, depth + 1); (!t.is_empty()).then_some(t) }).take(4).collect();
            if !bits.is_empty() { bits.join(" · ") } else if let Some(evs) = map.get("events").and_then(Value::as_array).filter(|e| !e.is_empty()) { format!("{} recorded events", evs.len()) } else { String::new() }
        }
    }
}

fn transcripts_list(hive: &Hive) -> Vec<Value> {
    hive.db.all("select id, scope, title, data_json, updated from objects where status not in ('deleted','archived') and kind='transcript' order by updated desc, id desc limit 300", &[]).into_iter().map(|r| {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let text = { let t = s(&d["text"]); if !t.trim().is_empty() { t } else { s(&r["title"]) } };
        json!({"id":r["id"],"title":short(text.trim(), 96),"text":text,"scope":r["scope"],"target":s(&d["target"]),"at":d["at"].as_i64().unwrap_or_else(|| r["updated"].as_i64().unwrap_or(0)),"updated":r["updated"],"origin":d["_origin"]})
    }).collect()
}

fn brief_bundle(hive: &Hive) -> Value {
    let active_ws = hive.db.get("select slug, path from projects where trim(coalesce(path,''))!='' order by id desc limit 1", &[])
        .or_else(|| hive.db.get("select project as slug, '' as path from tasks where trim(coalesce(project,''))!='' order by updated desc limit 1", &[]));
    let (ws_folder, ws_proj) = match active_ws {
        Some(r) => (s(&r["path"]), s(&r["slug"])),
        None => ("/workspace".into(), String::new()),
    };
    let eff_folder = if ws_folder.is_empty() && ws_proj.is_empty() { "/workspace".into() } else { ws_folder };
    json!({
        "personal": crate::hive::brief::compile_context_brief(hive, "", "", None),
        "workspace": crate::hive::brief::compile_context_brief(hive, &eff_folder, &ws_proj, None),
        "workspace_label": if !ws_proj.is_empty() { ws_proj } else { "Active workspace".into() },
    })
}

pub fn slice(hive: &Hive, tab: &str, item_id: i64) -> Value {
    if item_id > 0 {
        return match hive.db.get("select id, data_json from objects where id=?", args!(item_id)) {
            Some(r) => {
                let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
                let origin = d["_origin"].clone();
                json!({"ok": true, "id": item_id, "data": d, "origin": origin})
            }
            None => json!({"ok": false, "id": item_id, "data": {}}),
        };
    }
    match tab.trim() {
        "transcripts" => json!({"ok": true, "transcripts": transcripts_list(hive)}),
        "brief" => json!({"ok": true, "brief": brief_bundle(hive)}),
        "agents" | "diagnostics" => json!({"ok": true, "tools": tool_telemetry(hive, "")}),
        "triage" => { let c = crate::hive::rule_triage::compute_triage_clusters(hive); json!({"ok": true, "triage_clusters": c, "triage": c}) }
        _ => json!({"ok": true}),
    }
}

pub fn snapshot(hive: &Hive) -> Value { snapshot_inner(hive, None) }

pub fn snapshot_for_view(hive: &Hive, initial_tab: &str) -> Value {
    let tab = match initial_tab.trim() {
        "people" | "facts" | "defaults" | "prefs" | "rules" | "playbooks" | "transcripts" | "data" | "brief" | "agents" | "diagnostics" => initial_tab.trim(),
        _ => "people",
    };
    snapshot_inner(hive, Some(tab))
}

fn snapshot_inner(hive: &Hive, light_tab: Option<&str>) -> Value {
    let is_light = light_tab.is_some();
    let tab = light_tab.unwrap_or("");
    let gterms = goal_terms(hive);
    let inf_map = crate::hive::catchup_view::memory_influences_map(hive);
    let mut contacts = Vec::new();
    let mut profiles = Vec::new();
    let mut playbooks = Vec::new();
    for r in hive.db.all("select * from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by updated desc limit 500", &[]) {
        let tier = s(&r["tier"]);
        let m: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        let (id, acks, exps, pin, hid) = (r["id"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0), r["exposures"].as_i64().unwrap_or(0), m["pinned"] == true, m["hidden"] == true);
        let blob = format!("{} {} {} {}", s(&r["key"]), s(&r["title"]), s(&r["value"]), s(&m["org"]));
        let score = rank_score(&blob, acks, exps, pin, hid, &gterms)
            + if tier == "contact" && !hid { contact_closeness_bonus(&s(&r["key"]), &s(&r["title"]), &s(&m["org"]), &s(&r["value"])) } else { 0 };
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
            let summary_text = [clean_preview(&d["items_or_params"], 0), clean_preview(&d["summary"], 0), clean_preview(&d, 0)].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
            if is_light {
                json!({"id":r["id"],"scope":r["scope"],"title":r["title"],"platform":s(&d["platform"]),"summary_text":short(&summary_text,220),"pinned":pin,"hidden":hid,"score":score,"updated":r["updated"],"_light":true})
            } else {
                json!({"id":r["id"],"scope":r["scope"],"title":r["title"],"data":d,"summary_text":summary_text,"pinned":pin,"hidden":hid,"score":score,"updated":r["updated"]})
            }
        }).collect();
    sort_by_score(&mut defaults);
    let hidden_kinds = "('action_default','transcript','hive_event','ui_drafts','manager_status','manager_decision','clarification_trajectory','life_planner_history','intent_audit','feature_map','approval_allow','index_life_config','life_planner_config','hive_config','compiled_brief')";
    let object_kinds: Vec<Value> = hive.db.all(&format!("select kind, count(*) as count from objects where status not in ('deleted','archived') and kind not in {hidden_kinds} group by kind order by count desc, kind asc"), &[]);
    let total_objects: i64 = object_kinds.iter().filter_map(|r| r["count"].as_i64()).sum();
    let map_obj = |r: Value| {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let summary_text = [clean_preview(&d["summary"], 0), clean_preview(&d["rationale"], 0), clean_preview(&d["text"], 0), clean_preview(&d["items_or_params"], 0), clean_preview(&d, 0)].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
        if is_light {
            json!({"id":r["id"],"kind":r["kind"],"scope":r["scope"],"status":r["status"],"title":r["title"],"summary_text":short(&summary_text,220),"updated":r["updated"],"_light":true})
        } else {
            json!({"id":r["id"],"kind":r["kind"],"scope":r["scope"],"status":r["status"],"title":r["title"],"summary_text":short(&summary_text,220),"data":d,"origin":d["_origin"],"updated":r["updated"]})
        }
    };
    let objects: Vec<Value> = hive.db.all(&format!("select id, kind, scope, status, title, data_json, updated from objects where status not in ('deleted','archived') and kind not in {hidden_kinds} order by updated desc, id desc limit 260"), &[]).into_iter().map(&map_obj).collect();
    let total_transcripts = hive.db.get("select count(*) as n from objects where status not in ('deleted','archived') and kind='transcript'", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let transcripts = if !is_light || tab == "transcripts" { transcripts_list(hive) } else { Vec::new() };
    let rules: Vec<Value> = hive.db.all("select id, scope, text, quote, acks, at from rules where active=1 and coalesce(archived_at,0)=0 and coalesce(code,'')='' order by id desc limit 400", &[]).into_iter().map(|r| json!({"id":r["id"],"scope":s(&r["scope"]),"text":s(&r["text"]),"quote":s(&r["quote"]),"acks":r["acks"].as_i64().unwrap_or(0),"updated":r["at"]})).collect();
    let proposed_rules = crate::hive::rule_proposals::list_proposed_rules(hive, "", "");
    let triage_clusters = if is_light { Vec::new() } else { crate::hive::rule_triage::compute_triage_clusters(hive) };
    let triage_count = if is_light { crate::hive::rule_triage::count_triage_clusters(hive) } else { triage_clusters.len() };
    let projects: Vec<Value> = hive.db.all("select slug, coalesce(title,'') as title, coalesce(path,'') as path from projects where coalesce(status,'active')!='archived' order by updated desc limit 60", &[]).into_iter().filter_map(|p| {
        let sl = s(&p["slug"]); (!sl.trim().is_empty()).then(|| json!({"slug":sl,"title":if s(&p["title"]).trim().is_empty(){sl.clone()}else{s(&p["title"])},"scope":format!("project:{sl}"),"path":s(&p["path"])}))
    }).collect();
    let health = manager::health_report(hive);
    let brief = if !is_light || tab == "brief" { brief_bundle(hive) } else { json!({}) };
    let tools = if !is_light || tab == "agents" || tab == "diagnostics" { tool_telemetry(hive, "") } else { json!({"tools": []}) };
    json!({
        "summary": {"total_contacts":contacts.len(),"total_defaults":defaults.len(),"total_profiles":profiles.len(),"total_facts":profiles.len()+defaults.len(),"playbooks":playbooks.len(),"total_rules":rules.len(),"proposed_rules":proposed_rules.len(),"triage_clusters":triage_count,"total_transcripts":total_transcripts,"total_objects":total_objects,"open_decisions":health["open_decisions"].as_array().map(Vec::len).unwrap_or(0)},
        "rules_review_counts": {"proposed": proposed_rules.len(), "triage": triage_count},
        "contacts": contacts, "defaults": defaults, "profiles": profiles, "playbooks": playbooks,
        "rules": rules, "proposed_rules": proposed_rules, "triage_clusters": triage_clusters, "projects": projects, "transcripts": transcripts,
        "objects": objects, "object_kinds": object_kinds,
        "always_on": health["always_on_agents"], "decisions": health["open_decisions"], "archived": health["archived"], "brief": brief, "tools": tools,
        "_deferred": {"transcripts":is_light&&tab!="transcripts","brief":is_light&&tab!="brief","tools":is_light&&tab!="agents"&&tab!="diagnostics","triage":is_light}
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
        "pin" | "hide" => {
            let (is_pin, flag, id) = (kind.trim() == "pin", body[if kind.trim() == "pin" { "pinned" } else { "hidden" }] == true, body["id"].as_i64().unwrap_or(0));
            if body["obj"] == true {
                let row = hive.db.get("select data_json from objects where id=?", args!(id)).ok_or("Object not found.")?;
                let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
                d[if is_pin { "_pinned" } else { "_hidden" }] = json!(flag);
                if flag { d[if is_pin { "_hidden" } else { "_pinned" }] = json!(false); }
                ops::update_object(hive, id, &json!({"data": d}))?;
                json!({"ok": true})
            } else { memory::update_entry(&hive.db, id, &json!({(if is_pin { "pinned" } else { "hidden" }): flag}))? }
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
        "archive_memory" => { let r = memory::archive_row(&hive.db, body["id"].as_i64().unwrap_or(0), 0, "owner archived")?; manager::prune_stale_decisions(hive); r }
        "archive_object" => {
            let oid = body["id"].as_i64().unwrap_or(0);
            if oid <= 0 { return Err("Give a valid object id.".into()); }
            hive.db.run("update objects set status='archived', updated=? where id=?", args!(crate::db::now(), oid));
            json!({"ok": true})
        }
        "edit_rule" => {
            let rid = body["id"].as_i64().unwrap_or(0);
            let text = s(&body["text"]);
            if rid <= 0 || text.trim().is_empty() { return Err("Give a valid rule id and text.".into()); }
            let scope = s(&body["scope"]);
            hive.db.run("update rules set text=?, scope=? where id=?", args!(text.trim(), scope.trim(), rid));
            json!({"ok": true})
        }
        "archive_rule" => {
            let rid = body["id"].as_i64().unwrap_or(0);
            if rid <= 0 { return Err("Give a valid rule id.".into()); }
            hive.db.run("update rules set active=0, status='archived', archived_at=? where id=?", args!(crate::db::now(), rid)); manager::prune_stale_decisions(hive);
            json!({"ok": true})
        }
        "dry_run_rule" => {
            let id = body["id"].as_i64().unwrap_or(0);
            let dr = crate::hive::rule_proposals::dry_run_proposal(hive, id, body)?;
            json!({"ok": true, "id": id, "dry_run": dr})
        }
        "edit_rule_proposal" => crate::hive::rule_proposals::edit_rule_proposal(hive, body["id"].as_i64().unwrap_or(0), body)?,
        "confirm_rule_proposal" => crate::hive::rule_proposals::confirm_rule_proposal(hive, body["id"].as_i64().unwrap_or(0), body)?,
        "dismiss_rule_proposal" => crate::hive::rule_proposals::dismiss_rule_proposal(hive, body["id"].as_i64().unwrap_or(0))?,
        "resolve_triage_cluster" => {
            let mut r = crate::hive::rule_triage::resolve_triage_cluster(hive, body)?;
            r["triage_clusters"] = json!(crate::hive::rule_triage::compute_triage_clusters(hive));
            r
        }
        "restore" => manager::restore_item(hive, &s(&body["item_kind"]), body["id"].as_i64().unwrap_or(0))?,
        "resolve_decision" => manager::resolve_decision(hive, body["id"].as_i64().unwrap_or(0), &s(&body["choice"]))?,
        "consolidate" => manager::run_manager_cycle(hive),
        "toggle_index_life" => manager::save_index_life_config(hive, &json!({"enabled": body["enabled"] == true}))?,
        "save_brief" => crate::hive::brief::save_config_or_override(hive, &json!({"mode": s(&body["mode"]), "brief_text": s(&body["brief_text"])}))?,
        "reset_brief" => crate::hive::brief::save_config_or_override(hive, &json!({"mode": s(&body["mode"]), "reset": true}))?,
        other => return Err(format!("Unknown knowledge action '{other}'.")),
    };
    hive.bump();
    if let Some(o) = res.as_object_mut() { o.insert("snapshot".into(), snapshot(hive)); }
    Ok(res)
}

const KB_HTML: &str = include_str!("../../../product-design/web/knowledge.html");

pub fn render_html(snap: &Value, initial_tab: &str) -> String {
    render_html_with_chrome(snap, initial_tab, false)
}

pub fn render_html_with_chrome(snap: &Value, initial_tab: &str, single_chrome: bool) -> String {
    render_html_with_focus(snap, initial_tab, single_chrome, "")
}

pub fn render_html_with_focus(snap: &Value, initial_tab: &str, single_chrome: bool, initial_open: &str) -> String {
    let tab = match initial_tab.trim() {
        "people" | "facts" | "defaults" | "prefs" | "rules" | "playbooks" | "transcripts" | "data" | "brief" | "agents" | "diagnostics" => initial_tab.trim(),
        _ => "people",
    };
    let focus: String = initial_open.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-')).take(64).collect();
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    KB_HTML
        .replace("/*kb*/{}", &init)
        .replace("/*kb_tab*/", tab)
        .replace("/*kb_open*/", &focus)
        .replace("/*kb_single*/0", if single_chrome { "1" } else { "0" })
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
        let _ = ops::put_object(&hive, &json!({"kind":"transcript","scope":"","title":"Voice memo","data":{"text":"Remember to buy running shoes tomorrow","target":"dictation","at":1797826983544i64}})).unwrap();
        hive.db.run("insert into rules(text,quote,scope,at,active) values('Always keep replies brief','keep replies brief','',?,1)", args!(crate::db::now()));
        let cyc = manager::run_manager_cycle(&hive);
        assert_eq!(cyc["hygiene"]["contacts_merged"].as_u64(), Some(1));
        assert!(cyc["hygiene"]["orgs_unified"].as_u64().unwrap_or(0) >= 1);
        let snap = snapshot(&hive);
        assert_eq!(snap["contacts"].as_array().unwrap().len(), 4);
        assert_eq!(snap["transcripts"].as_array().unwrap().len(), 1);
        assert_eq!(snap["summary"]["total_transcripts"].as_i64(), Some(1));
        assert!(snap["rules"].as_array().unwrap().iter().any(|r| s(&r["text"]).contains("brief")));
        assert!(!snap["object_kinds"].as_array().unwrap().iter().any(|k| k["kind"] == "transcript"), "transcripts live in dedicated Transcriptions tab, not All Data");
        assert!(snap["objects"].as_array().unwrap().iter().any(|o| o["kind"] == "opportunity" && o["title"] == "Book winter return flight"));
        assert!(snap["object_kinds"].as_array().unwrap().iter().any(|k| k["kind"] == "person_profile"));
        let cm = snap["always_on"].as_array().unwrap().iter().find(|a| a["id"] == "consolidation_manager").unwrap();
        assert!(cm["history"][0]["changes"].as_array().is_some_and(|c| c.iter().any(|x| x["kind"] == "opportunity")));
        let arch = handle_action(&hive, &json!({"kind":"archive_object","id":opp_id})).unwrap();
        assert!(!arch["snapshot"]["objects"].as_array().unwrap().iter().any(|o| o["id"] == opp_id));
        let def = snap["defaults"].as_array().unwrap().iter().find(|d| s(&d["title"]) == "Flight Defaults").unwrap();
        assert!(s(&def["summary_text"]).contains("EVA Air") && !s(&def["summary_text"]).contains("[object Object]"));
        let sis = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["email"]) == "alex@example.com").unwrap();
        let rand = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["key"]) == "Random Call").unwrap();
        assert_eq!(s(&sis["org"]), "Chen Family");
        // Family contacts (Father/Mother/Sister) must outrank non-family contacts by default, without substring false positives.
        let top_key = s(&snap["contacts"][0]["key"]);
        assert!(top_key.contains("Dad") || top_key.contains("Mom") || top_key.contains("Sister"), "expected family contact first, got {top_key}");
        assert!(contact_closeness_bonus("Dad (Sam)", "Father", "Chen Family", "Calls") > contact_closeness_bonus("Dr. Morgan", "Prof. of ECE", "University", "Notes"));
        assert!(contact_closeness_bonus("Dad (Sam)", "Father", "Chen Family", "Calls") > contact_closeness_bonus("Jordan Lee", "Corporate partnership sponsor", "Club", "Notes"));
        assert!(contact_closeness_bonus("Dad (Sam)", "Father", "Chen Family", "Calls") > contact_closeness_bonus("Pat Kim", "Family Friend Peer", "", "Notes"));
        assert_eq!(contact_closeness_bonus("Taylor Morgan", "Strategy", "American Family Ventures", "LinkedIn"), 0, "corporate org containing 'Family' must not receive family closeness bonus");
        assert!(contact_closeness_bonus("Mom (Grace)", "Mother", "Chen Family", "Calls") > 11 * 40, "immediate family must outrank heavily acknowledged peers");
        assert!(contact_closeness_bonus("Grandma", "Grandmother", "", "Calls") > contact_closeness_bonus("Alex", "Close Peer", "Club", "Notes"));
        assert!(sis["score"].as_i64().unwrap_or(0) > rand["score"].as_i64().unwrap_or(0));
        let sid = sis["id"].as_i64().unwrap();
        let _ = handle_action(&hive, &json!({"kind":"pin","obj":false,"id":sid,"pinned":true})).unwrap();
        let ed = handle_action(&hive, &json!({"kind":"edit_memory","id":sid,"org":"Chen Family","value":"Primary channel: Messaging + Email"})).unwrap();
        let sis2 = ed["snapshot"]["contacts"].as_array().unwrap().iter().find(|c| c["id"] == sid).unwrap();
        assert!(sis2["score"].as_i64().unwrap_or(0) > rand["score"].as_i64().unwrap_or(0));
        assert!(s(&sis2["value"]).contains("Email"));
        assert!(ed["snapshot"]["always_on"].as_array().unwrap().iter().any(|a| a["id"] == "consolidation_manager" && a["last_run_at"].as_i64().unwrap_or(0) > 0));
        let pulse = clean_preview(&json!({"events":[{"at":1797123456789i64,"kind":"wake"},{"at":1797123499999i64,"kind":"sleep"}]}), 0);
        assert!(!pulse.contains("1797") && !pulse.contains("events: at:"));
        let html = render_html(&ed["snapshot"], "overview");
        assert!(html.contains("All Data") && html.contains("Facts") && !html.contains("data-tab=\"transcripts\"") && html.contains("EVA Air") && html.contains("renderObj") && html.contains("300px minmax(0,1fr)") && !html.contains(".kb-pills") && !html.contains("#fff") && !html.contains("[object Object]") && html.contains("rawTab='people'"));
        assert!(!html.contains("data-native=\"hive://memory/vault\""), "Logins moved to Settings, not Knowledge Base bar");
        assert!(render_html_with_chrome(&ed["snapshot"], "rules", true).contains("singleMode=1"));
        let focused = render_html_with_focus(&ed["snapshot"], "agents", true, "a:continuous_indexer");
        assert!(focused.contains("open='a:continuous_indexer'") && render_html_with_focus(&ed["snapshot"], "agents", true, "a:bad'\"<script>").contains("open='a:badscript'"));
        assert!(render_html(&ed["snapshot"], "agents").contains("rawTab='agents'"));
        assert!(render_html(&ed["snapshot"], "diagnostics").contains("rawTab='diagnostics'"));
        assert!(render_html(&ed["snapshot"], "data").contains("rawTab='data'"));
        assert!(render_html(&ed["snapshot"], "facts").contains("rawTab='facts'"));
        assert!(render_html(&ed["snapshot"], "transcripts").contains("rawTab='transcripts'"));
        assert!(render_html(&ed["snapshot"], "rules").contains("rawTab='rules'"));
        // Lightweight initial view defers heavy object blobs & secondary tabs, hydrating via slice().
        let fast = snapshot_for_view(&hive, "people");
        assert_eq!(fast["_deferred"]["transcripts"], json!(true));
        assert_eq!(fast["_deferred"]["brief"], json!(true));
        assert_eq!(fast["_deferred"]["tools"], json!(true));
        assert!(fast["transcripts"].as_array().unwrap().is_empty());
        assert_eq!(fast["summary"]["total_transcripts"].as_i64(), Some(1));
        assert_eq!(fast["defaults"][0]["_light"], json!(true));
        let sl_tr = slice(&hive, "transcripts", 0);
        assert_eq!(sl_tr["transcripts"].as_array().unwrap().len(), 1);
        let def_id = fast["defaults"][0]["id"].as_i64().unwrap();
        let sl_item = slice(&hive, "", def_id);
        assert_eq!(sl_item["ok"], json!(true));
        assert!(sl_item["data"].to_string().contains("EVA Air"));
        // Proposals, triage slice, Glass-Box actions & anti-clutter HTML assertions.
        let pr = crate::hive::rule_proposals::propose_rule(&hive, &json!({"text":"Never use `legacy_bad_token`","scope":"","path_glob":"**/*.rs","verifier_snippet":{"kind":"diff_ban","added_literals":["legacy_bad_token"]}})).unwrap();
        let pid = pr["id"].as_i64().unwrap();
        hive.db.run("insert into rules(text,quote,scope,at,active,status) values('Always keep replies brief and direct','brief','',2,1,'active')", &[]);
        let snap2 = snapshot(&hive);
        assert_eq!((snap2["proposed_rules"].as_array().unwrap().len(), snap2["rules_review_counts"]["proposed"].as_i64()), (1, Some(1)));
        let sl_tri = slice(&hive, "triage", 0);
        assert!(sl_tri["triage_clusters"].as_array().is_some_and(|a| !a.is_empty()));
        let dr_act = handle_action(&hive, &json!({"kind":"dry_run_rule","id":pid,"text":"Never use `legacy_bad_token`","scope":""})).unwrap();
        assert_eq!(dr_act["dry_run"]["clean"], json!(true));
        assert_eq!(handle_action(&hive, &json!({"kind":"edit_rule_proposal","id":pid,"text":"Never use `legacy_bad_token_v2`","scope":""})).unwrap()["ok"], json!(true));
        assert_eq!(handle_action(&hive, &json!({"kind":"confirm_rule_proposal","id":pid,"text":"Never use `legacy_bad_token_v2`","scope":""})).unwrap()["ok"], json!(true));
        assert_eq!(snapshot(&hive)["proposed_rules"].as_array().unwrap().len(), 0);
        let pid2 = crate::hive::rule_proposals::propose_rule(&hive, &json!({"text":"Another proposal","scope":""})).unwrap()["id"].as_i64().unwrap();
        assert_eq!(handle_action(&hive, &json!({"kind":"dismiss_rule_proposal","id":pid2})).unwrap()["ok"], json!(true));
        let cid = s(&sl_tri["triage_clusters"][0]["id"]);
        let tr_res = handle_action(&hive, &json!({"kind":"resolve_triage_cluster","cluster_id":cid,"action":"keep"})).unwrap();
        assert!(tr_res["ok"] == json!(true) && tr_res["triage_clusters"].is_array());
        let r_html = render_html_with_chrome(&snapshot(&hive), "rules", true);
        assert!(!r_html.contains("#fff") && !r_html.contains("<select") && !r_html.contains('▸') && !r_html.contains('▶') && r_html.contains("Activate rule") && r_html.contains("Dismiss proposal"));
    }
}
