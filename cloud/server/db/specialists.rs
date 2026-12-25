//! Generalized cross-project domain auto-specialization engine and dormant reusable specialist registry.
use crate::{db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

const LOOKBACK_MS: i64 = 30 * 86_400_000;
struct DomainSpec { domain: &'static str, title: &'static str, description: &'static str, signals: &'static [&'static str] }
const DOMAINS: &[DomainSpec] = &[
    DomainSpec { domain: "social_publishing", title: "Social Publishing Steward", description: "Cross-project social posts, threads, launch announcements, and publishing queues.", signals: &["post on x", "twitter", "linkedin", "social post", "publishing queue", "tweet"] },
    DomainSpec { domain: "newsletter_outreach", title: "Newsletter & Outreach Steward", description: "Newsletters, email announcements, subscriber updates, and outreach broadcasts.", signals: &["newsletter", "email announcement", "outreach", "broadcast", "mailing list"] },
    DomainSpec { domain: "podcast_media", title: "Podcast & Media Steward", description: "Podcast episodes, YouTube uploads, video demos, and audio editing workflows.", signals: &["podcast", "episode", "youtube", "video demo", "audio edit"] },
    DomainSpec { domain: "release_distribution", title: "Release & Distribution Steward", description: "App store submissions, TestFlight builds, package releases, and changelogs.", signals: &["app store", "testflight", "release", "publish package", "changelog"] },
    DomainSpec { domain: "personal_site", title: "Personal Site & Writing Steward", description: "Personal websites, portfolios, case studies, and blog posts across projects.", signals: &["personal website", "portfolio", "blog post", "personal site"] },
];

fn slugify_domain(raw: &str) -> String {
    let (mut out, mut sep) = (String::with_capacity(raw.len().min(64)), true);
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() { out.push(ch.to_ascii_lowercase()); sep = false; } else if !sep { out.push('_'); sep = true; }
        if out.len() >= 64 { break; }
    }
    out.trim_end_matches('_').to_string()
}
fn normalize_status(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() { "dormant" => Ok("dormant"), "active" => Ok("active"), "archived" => Ok("archived"), o => Err(format!("Unknown specialist status '{o}' (use dormant|active|archived).")) }
}
fn is_system_service(t: &str) -> bool { ["index my life", "learn about me", "consolidation manager", "ambient manager"].iter().any(|p| t.trim().to_ascii_lowercase().starts_with(p)) }
fn matches_phrase(hay: &str, phrase: &str) -> bool {
    let (b, suf_ok, mut off) = (hay.as_bytes(), phrase.rsplit(' ').next().is_some_and(|w| w.len() >= 4), 0);
    while let Some(rel) = hay[off..].find(phrase) {
        let (st, en) = (off + rel, off + rel + phrase.len());
        let left = st == 0 || !b[st - 1].is_ascii_alphanumeric();
        let right = en == b.len() || !b[en].is_ascii_alphanumeric() || (suf_ok && ["s", "es", "ed", "ing"].iter().any(|x| hay[en..].starts_with(x) && { let e = en + x.len(); e == b.len() || !b[e].is_ascii_alphanumeric() }));
        if left && right { return true; }
        off = st + 1;
    }
    false
}
fn classify_domain(text: &str) -> Option<&'static DomainSpec> {
    let hay = text.to_ascii_lowercase();
    DOMAINS.iter().filter_map(|sp| {
        let sc: usize = sp.signals.iter().filter(|sg| matches_phrase(&hay, sg)).map(|sg| 1 + usize::from(sg.contains(' '))).sum();
        (sc > 0).then_some((sp, sc))
    }).max_by_key(|(_, sc)| *sc).map(|(sp, _)| sp)
}
fn suggested_prompt(spec: &DomainSpec, projects: &[String]) -> String {
    let scope = if projects.is_empty() { "across recurring sessions".into() } else { format!("across projects ({})", projects.join(", ")) };
    format!("You are the reusable {} specialist, dormant until summoned. Own {} {scope}.", spec.title, spec.description)
}
fn parse_projects(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in v.as_array().into_iter().flatten() { let t = s(x).trim().to_string(); if !t.is_empty() && !out.iter().any(|e| e.eq_ignore_ascii_case(&t)) { out.push(t); } }
    out
}
fn specialist_entry(id: i64, scope: &str, title: &str, status: &str, data: &Value) -> Value {
    let (dr, tr) = (s(&data["domain"]), s(&data["title"]));
    json!({"id": id, "domain": slugify_domain(if dr.is_empty() { scope } else { &dr }), "title": if tr.is_empty() { title } else { &tr }, "description": s(&data["description"]), "status": status, "task_id": data["task_id"].as_i64().unwrap_or(0), "agent_id": data["agent_id"].as_i64().unwrap_or(0), "projects": parse_projects(&data["projects"]), "prompt": s(&data["prompt"]), "last_used_at": data["last_used_at"].as_i64().unwrap_or(0), "use_count": data["use_count"].as_i64().unwrap_or(0)})
}
fn query_user_tasks(hive: &Hive, extra_where: &str, params: &[Value], limit: i64) -> Vec<Value> {
    hive.db.all(&format!("select t.id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(t.mode,'worker') as mode, t.status, coalesce(a.status,'') as ast, coalesce(t.agent_id,0) as agent_id, coalesce(t.thread_root_id,0) as thread_root_id, max(coalesce(t.updated,0), coalesce(t.at,0)) as ts from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and coalesce(t.quote,'')!='Imported session' and coalesce(t.mode,'worker') not in ('background','system','service') and coalesce(a.role,'') not in ('orchestrator','system','manager','service') and not (json_valid(r.context) and (coalesce(json_extract(r.context,'$.personal_audit_mode'),'')!='' or coalesce(json_extract(r.context,'$.personal_audit_depth'),'')!='')) and ({extra_where}) order by ts desc, t.id desc limit {limit}"), params)
}

pub fn detect_specialization_candidates(hive: &Hive) -> Vec<Value> {
    let registered: HashSet<String> = hive.db.all("select scope, data_json from objects where kind='specialist_agent' and status in ('active','dormant')", &[]).into_iter().filter_map(|r| {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
        let dom = slugify_domain(if s(&d["domain"]).is_empty() { s(&r["scope"]) } else { s(&d["domain"]) }.as_str());
        (!dom.is_empty()).then_some(dom)
    }).collect();
    struct Bucket { spec: &'static DomainSpec, projects: BTreeMap<String, String>, sessions: HashSet<String>, task_count: usize, samples: Vec<String> }
    let mut buckets: HashMap<&'static str, Bucket> = HashMap::new();
    for r in query_user_tasks(hive, "max(coalesce(t.updated,0), coalesce(t.at,0))>=?", args!(now().saturating_sub(LOOKBACK_MS)), 600) {
        let (title, quote, proj) = (s(&r["title"]).trim().to_string(), s(&r["quote"]).trim().to_string(), s(&r["project"]).trim().to_string());
        let Some(spec) = (!is_system_service(&title)).then(|| classify_domain(&format!("{title} {quote}"))).flatten().filter(|sp| !registered.contains(sp.domain)) else { continue };
        let e = buckets.entry(spec.domain).or_insert_with(|| Bucket { spec, projects: BTreeMap::new(), sessions: HashSet::new(), task_count: 0, samples: Vec::new() });
        e.task_count += 1;
        if !proj.is_empty() { e.projects.entry(proj.to_ascii_lowercase()).or_insert(proj); }
        let (aid, root, tid) = (r["agent_id"].as_i64().unwrap_or(0), r["thread_root_id"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0));
        e.sessions.insert(if aid > 0 { format!("a:{aid}") } else if root > 0 { format!("r:{root}") } else { format!("t:{tid}") });
        if !title.is_empty() && e.samples.len() < 5 { let t = short(&title, 100); if !e.samples.iter().any(|x| x.eq_ignore_ascii_case(&t)) { e.samples.push(t); } }
    }
    let mut cands: Vec<Bucket> = buckets.into_values().filter(|b| b.projects.len() >= 2 || b.sessions.len() >= 3).collect();
    cands.sort_by(|a, b| b.projects.len().cmp(&a.projects.len()).then_with(|| b.task_count.cmp(&a.task_count)).then_with(|| a.spec.domain.cmp(b.spec.domain)));
    cands.into_iter().map(|b| { let projects: Vec<String> = b.projects.into_values().collect(); json!({"domain": b.spec.domain, "title": b.spec.title, "description": b.spec.description, "projects": &projects, "task_count": b.task_count, "sample_titles": b.samples, "suggested_prompt": suggested_prompt(b.spec, &projects)}) }).collect()
}

pub fn propose_specializations(hive: &Hive) -> usize {
    let mut created = 0usize;
    for cand in detect_specialization_candidates(hive) {
        let (domain, scope) = (s(&cand["domain"]), format!("specialist:{}", s(&cand["domain"])));
        if domain.is_empty() || hive.db.get("select 1 from objects where kind='manager_decision' and lower(scope)=lower(?) and status in ('open','dismissed') limit 1", args!(&scope)).is_some() { continue; }
        let (title, projects, n) = (s(&cand["title"]), parse_projects(&cand["projects"]), cand["task_count"].as_u64().unwrap_or(0));
        let where_str = if projects.is_empty() { "multiple sessions".into() } else { format!("{} projects ({})", projects.len(), projects.join(", ")) };
        let summary = short(&format!("Detected {n} recurring {domain} tasks across {where_str}. Spin up a dormant reusable {title}?"), 360);
        let pay = json!({"kind": "manager_decision", "scope": &scope, "status": "open", "title": short(&format!("Spin up {title}?"), 120), "data": {"decision_kind": "specialist_proposal", "item_type": "specialist", "item_a_id": 0, "item_b_id": 0, "domain": &domain, "specialist_title": &title, "description": &cand["description"], "projects": &projects, "task_count": n, "sample_titles": &cand["sample_titles"], "suggested_prompt": &cand["suggested_prompt"], "summary": &summary, "recommendation": "create_specialist", "options": [{"choice": "create_specialist", "label": format!("Create {title} (Recommended)"), "recommended": true}, {"choice": "dismiss", "label": "Not now", "recommended": false}], "urgent": false}});
        if ops::put_object(hive, &pay).is_ok() { created += 1; }
    }
    created
}

pub fn list_specialists(hive: &Hive) -> Vec<Value> {
    let (mut domains, mut tasks, mut agents, mut items) = (HashSet::new(), HashSet::new(), HashSet::new(), Vec::<(i64, i64, i64, Value)>::new());
    for r in hive.db.all("select id, scope, status, title, data_json, updated from objects where kind='specialist_agent' and status!='deleted' order by updated desc, id desc limit 100", &[]) {
        let (id, sc, st, ttl, upd) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]), s(&r["status"]), s(&r["title"]), r["updated"].as_i64().unwrap_or(0));
        let data: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let entry = specialist_entry(id, &sc, &ttl, &st, &data);
        let (dom, tid, aid) = (s(&entry["domain"]), entry["task_id"].as_i64().unwrap_or(0), entry["agent_id"].as_i64().unwrap_or(0));
        if !dom.is_empty() { domains.insert(dom); }
        if tid > 0 { tasks.insert(tid); }
        if aid > 0 { agents.insert(aid); }
        if st != "archived" { items.push((entry["last_used_at"].as_i64().unwrap_or(0), upd, id, entry)); }
    }
    for r in query_user_tasks(hive, "coalesce(t.mode,'worker')!='checklist' and (coalesce(t.mode,'')='specialist' or (trim(coalesce(t.project,''))='' and coalesce(t.pinned,0)=1))", &[], 60) {
        let (tid, aid, title, quote, mode) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["title"]).trim().to_string(), s(&r["quote"]).trim().to_string(), s(&r["mode"]));
        if title.is_empty() || is_system_service(&title) || (tid > 0 && tasks.contains(&tid)) || (aid > 0 && agents.contains(&aid)) { continue; }
        let (rst, ast) = (s(&r["status"]), s(&r["ast"]));
        let eff = if rst == "working" && ast == "idle" { "idle" } else { rst.as_str() };
        if mode != "specialist" && !matches!(eff, "idle" | "done" | "open") { continue; }
        let matched = classify_domain(&format!("{title} {quote}"));
        let dom = matched.map_or_else(|| slugify_domain(&title), |sp| sp.domain.to_string());
        if dom.is_empty() || !domains.insert(dom.clone()) { continue; }
        if tid > 0 { tasks.insert(tid); }
        if aid > 0 { agents.insert(aid); }
        let (st, desc, last_at) = (if mode == "specialist" && eff == "working" { "active" } else { "dormant" }, matched.map_or("Reusable dormant specialist session.", |sp| sp.description), r["ts"].as_i64().unwrap_or(0));
        let uses = if aid > 0 { hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(mode,'worker')!='checklist'", args!(aid)).and_then(|x| x["n"].as_i64()).unwrap_or(1).max(1) } else { 1 };
        items.push((last_at, last_at, 0, specialist_entry(0, &dom, &title, st, &json!({"domain": &dom, "title": short(&title, 120), "description": desc, "task_id": tid, "agent_id": aid, "projects": [], "prompt": short(&quote, 500), "last_used_at": last_at, "use_count": uses}))));
    }
    items.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
    items.into_iter().map(|(_, _, _, v)| v).collect()
}

pub fn register_specialist(hive: &Hive, b: &Value) -> Result<Value, String> {
    let title = short(s(&b["title"]).trim(), 120);
    if title.is_empty() { return Err("Give a non-empty specialist title.".into()); }
    let domain = slugify_domain(if s(&b["domain"]).trim().is_empty() { s(&b["scope"]) } else { s(&b["domain"]) }.as_str());
    if domain.is_empty() { return Err("Give a valid specialist domain.".into()); }
    let status = if s(&b["status"]).trim().is_empty() { "dormant" } else { normalize_status(&s(&b["status"]))? };
    let existing = b["id"].as_i64().filter(|&n| n > 0).and_then(|id| hive.db.get("select id, data_json from objects where id=? and kind='specialist_agent' and status!='deleted'", args!(id)))
        .or_else(|| hive.db.get("select id, data_json from objects where kind='specialist_agent' and lower(scope)=lower(?) and status!='deleted' order by id desc limit 1", args!(&domain)));
    let (eid, prev) = (existing.as_ref().and_then(|r| r["id"].as_i64()), existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({})));
    let (projects, spec) = (if b["projects"].is_array() { parse_projects(&b["projects"]) } else { parse_projects(&prev["projects"]) }, DOMAINS.iter().find(|d| d.domain == domain));
    let description = if b["description"].is_string() { short(s(&b["description"]).trim(), 300) } else if !s(&prev["description"]).is_empty() { s(&prev["description"]) } else { spec.map_or_else(String::new, |sp| sp.description.to_string()) };
    let prompt = if b["prompt"].is_string() { short(s(&b["prompt"]).trim(), 2000) } else if b["suggested_prompt"].is_string() { short(s(&b["suggested_prompt"]).trim(), 2000) } else if !s(&prev["prompt"]).is_empty() { s(&prev["prompt"]) } else { spec.map_or_else(String::new, |sp| suggested_prompt(sp, &projects)) };
    let (task_id, agent_id) = (b["task_id"].as_i64().or_else(|| prev["task_id"].as_i64()).unwrap_or(0).max(0), b["agent_id"].as_i64().or_else(|| prev["agent_id"].as_i64()).unwrap_or(0).max(0));
    let (use_count, last_used_at) = (b["use_count"].as_i64().or_else(|| prev["use_count"].as_i64()).unwrap_or(i64::from(status == "active")).max(0), b["last_used_at"].as_i64().or_else(|| prev["last_used_at"].as_i64()).unwrap_or_else(|| if status == "active" { now() } else { 0 }).max(0));
    let pay = json!({"kind": "specialist_agent", "scope": &domain, "status": status, "title": &title, "data": {"domain": &domain, "title": &title, "description": &description, "agent_id": agent_id, "task_id": task_id, "projects": &projects, "prompt": &prompt, "last_used_at": last_used_at, "use_count": use_count}});
    let saved = match eid { Some(id) => ops::update_object(hive, id, &pay)?, None => ops::put_object(hive, &pay)? };
    Ok(specialist_entry(saved["id"].as_i64().unwrap_or(0), &domain, &title, status, &saved["data"]))
}

pub fn set_specialist_state(hive: &Hive, id: i64, status: &str, task_id: Option<i64>, agent_id: Option<i64>) -> Result<Value, String> {
    if id <= 0 { return Err("Give a valid specialist id.".into()); }
    let new_status = normalize_status(status)?;
    let row = hive.db.get("select * from objects where id=? and kind='specialist_agent' and status!='deleted'", args!(id)).ok_or_else(|| format!("No specialist #{id}."))?;
    let (prev_status, scope, title) = (s(&row["status"]), s(&row["scope"]), s(&row["title"]));
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
    let (prev_tid, prev_uses, prev_used) = (data["task_id"].as_i64().unwrap_or(0), data["use_count"].as_i64().unwrap_or(0).max(0), data["last_used_at"].as_i64().unwrap_or(0).max(0));
    if let Some(tid) = task_id { data["task_id"] = json!(tid.max(0)); }
    if let Some(aid) = agent_id { data["agent_id"] = json!(aid.max(0)); }
    if new_status == "active" {
        if prev_status != "active" || task_id.is_some_and(|tid| tid > 0 && tid != prev_tid) { data["use_count"] = json!(prev_uses + 1); }
        data["last_used_at"] = json!(now().max(prev_used));
    }
    let saved = ops::update_object(hive, id, &json!({"status": new_status, "data": data}))?;
    Ok(specialist_entry(id, &scope, &title, new_status, &saved["data"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> std::sync::Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }
    fn add_task(hive: &Hive, p: &str, t: &str, q: &str, st: &str, mode: &str, pin: i64, aid: i64, ts: i64) -> i64 {
        hive.db.run("insert into tasks(project,title,quote,status,mode,pinned,agent_id,at,updated) values(?,?,?,?,?,?,?,?,?)", args!(p, t, q, st, mode, pin, aid, ts, ts))
    }
    #[test]
    fn detection_proposals_and_lifecycle_work_end_to_end() {
        let (hive, ts, old) = (test_hive(), now(), now() - 40 * 86_400_000);
        for (p, t, q, m, a, at) in [("alpha-app", "Send monthly newsletter", "Draft newsletter", "worker", 1, ts), ("alpha-app", "Email announcement for beta", "Outreach blast", "worker", 2, ts), ("alpha-app", "Index My Life — release check", "release sync", "worker", 3, ts), ("beta-app", "Background release monitor", "release daemon", "background", 4, ts), ("alpha-app", "Update personal website", "portfolio refresh", "worker", 5, old), ("beta-app", "Publish blog post", "portfolio article", "worker", 6, old)] { add_task(&hive, p, t, q, "done", m, 0, a, at); }
        assert!(detect_specialization_candidates(&hive).is_empty());
        for (p, t, q, a) in [("alpha-app", "Draft launch post on X", "Queue thread", 10), ("beta-app", "Prepare LinkedIn social post", "Add to publishing queue", 11), ("", "Edit podcast episode 1", "Audio edit pass", 20), ("", "Cut YouTube video demo", "Export clips", 21), ("", "Write podcast show notes", "Episode summary", 22)] { add_task(&hive, p, t, q, "done", "worker", 0, a, ts); }
        let cands = detect_specialization_candidates(&hive);
        let social = cands.iter().find(|c| c["domain"] == "social_publishing").expect("social");
        assert_eq!((cands.len(), &social["projects"], social["task_count"].as_u64()), (2, &json!(["alpha-app", "beta-app"]), Some(2)));
        assert_eq!((propose_specializations(&hive), propose_specializations(&hive)), (2, 0));
        let decs = crate::db::manager::open_decisions(&hive, "");
        let sdec = decs.iter().find(|d| d["data"]["domain"] == "social_publishing").expect("social decision");
        let res = crate::db::manager::resolve_decision(&hive, sdec["id"].as_i64().unwrap(), "create_specialist").unwrap();
        let sid = res["specialist"]["id"].as_i64().unwrap();
        assert_eq!((&res["specialist"]["domain"], &res["specialist"]["status"], res["specialist"]["use_count"].as_i64()), (&json!("social_publishing"), &json!("dormant"), Some(0)));
        assert!(register_specialist(&hive, &json!({"title": "", "domain": "social_publishing"})).is_err() && register_specialist(&hive, &json!({"title": "X", "domain": "---"})).is_err());
        add_task(&hive, "", "Podcast Production Desk", "Weekly podcast episode workflow", "idle", "worker", 1, 50, ts - 10_000);
        add_task(&hive, "", "Twitter Publishing Queue", "Post on X updates", "idle", "worker", 1, 51, ts - 5_000);
        let listed = list_specialists(&hive);
        assert_eq!((listed.len(), &listed[0]["domain"], listed.iter().filter(|x| x["domain"] == "social_publishing").count()), (2, &json!("podcast_media"), 1));
        let awake = set_specialist_state(&hive, sid, "active", Some(42), Some(7)).unwrap();
        let first_used = awake["last_used_at"].as_i64().unwrap();
        assert_eq!((&awake["status"], awake["task_id"].as_i64(), awake["agent_id"].as_i64(), awake["use_count"].as_i64()), (&json!("active"), Some(42), Some(7), Some(1)));
        assert!(first_used > 0 && list_specialists(&hive)[0]["id"].as_i64() == Some(sid));
        let asleep = set_specialist_state(&hive, sid, "dormant", None, None).unwrap();
        let awake2 = set_specialist_state(&hive, sid, "active", Some(99), None).unwrap();
        let arch = set_specialist_state(&hive, sid, "archived", None, None).unwrap();
        assert_eq!((&asleep["status"], asleep["use_count"].as_i64(), awake2["use_count"].as_i64(), &arch["status"]), (&json!("dormant"), Some(1), Some(2), &json!("archived")));
        assert!(list_specialists(&hive).iter().all(|x| x["domain"] != "social_publishing") && set_specialist_state(&hive, sid, "bogus", None, None).is_err());
    }
}
