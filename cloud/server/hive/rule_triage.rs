//! Deterministic legacy rule & memory confirmation cluster triage (zero LLM, 100% reversible).
// @synthesis: keyed triage cache on a lightweight (rules, memory, projects, triage_ack) DB fingerprint with singleflight guard, reused pre-computed semantic_embeddings vectors instead of synchronous ONNX forward passes, and pre-normalized O(N) text/scope keys before union-find clustering
use crate::{args, db::{embeddings, now, rules_ops}, hive::{manager, Hive}, ops};
use hive_protocol::{embeddings::{cosine_i8_unit, ENTITY_MEMORY, ENTITY_RULE}, short, str_val as s};
use hive_rules::{content_words, prose_tokens_overlap};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::{Arc, Mutex, OnceLock}};

type TriageCacheKey = (usize, PathBuf);
struct TriageCacheEntry { state_ver: u64, fingerprint: String, clusters: Arc<Vec<Value>> }
static TRIAGE_CACHE: OnceLock<Mutex<HashMap<TriageCacheKey, TriageCacheEntry>>> = OnceLock::new();
static TRIAGE_BUILD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
#[cfg(test)]
static TRIAGE_COMPUTE_COUNTS: OnceLock<Mutex<HashMap<TriageCacheKey, u64>>> = OnceLock::new();
#[cfg(test)]
pub(crate) fn triage_compute_count_for_test(hive: &Hive) -> u64 {
    TRIAGE_COMPUTE_COUNTS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).get(&cache_key(hive)).copied().unwrap_or(0)
}

fn cache_key(hive: &Hive) -> TriageCacheKey { ((&hive.db as *const crate::db::Db) as usize, hive.state.clone()) }
fn norm_rule_key(t: &str) -> String { t.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") }
fn triage_fingerprint(hive: &Hive) -> String {
    let Some(r) = hive.db.get("SELECT (SELECT count(*)||':'||coalesce(max(id),0)||':'||coalesce(max(at),0)||':'||coalesce(sum(overrides),0)||':'||coalesce(sum(acks),0)||':'||coalesce(sum(length(text)+length(coalesce(scope,''))),0) FROM rules WHERE active=1 AND coalesce(archived_at,0)=0 AND coalesce(code,'')='') AS rf, (SELECT count(*)||':'||coalesce(max(id),0)||':'||coalesce(max(updated),0)||':'||coalesce(sum(acks),0)||':'||coalesce(sum(length(key)+length(value)),0) FROM memory WHERE tier IN ('profile','playbook') AND coalesce(archived_at,0)=0 AND key!='chat.selection') AS mf, (SELECT count(*)||':'||coalesce(max(updated),0) FROM projects) AS pf, (SELECT coalesce(max(id),0)||':'||coalesce(max(updated),0)||':'||coalesce(max(length(data_json)),0) FROM objects WHERE kind='triage_ack' AND status!='deleted') AS af", &[]) else { return String::new(); };
    format!("{}|{}|{}|{}", s(&r["rf"]), s(&r["mf"]), s(&r["pf"]), s(&r["af"]))
}

fn load_acked(hive: &Hive) -> (Option<i64>, HashSet<String>) {
    let row = hive.db.get("select id, data_json from objects where kind='triage_ack' and status!='deleted' order by id desc limit 1", &[]);
    let id = row.as_ref().and_then(|r| r["id"].as_i64());
    let set = row.and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).and_then(|v| v["acked"].as_array().cloned()).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    (id, set)
}
fn save_acked(hive: &Hive, sig: &str) {
    let sig = sig.trim(); if sig.is_empty() { return; }
    let (id, mut set) = load_acked(hive);
    if !set.insert(sig.into()) { return; }
    let mut list: Vec<String> = set.into_iter().collect(); list.sort();
    let pay = json!({"kind":"triage_ack","scope":"global","status":"done","title":"Triage Confirmations","data":{"acked":list}});
    let _ = match id { Some(eid) => ops::update_object(hive, eid, &pay), None => ops::put_object(hive, &pay) };
}
fn group_indices<F: Fn(usize, usize) -> bool>(n: usize, cap: usize, linked: F) -> Vec<Vec<usize>> {
    let (mut par, mut sz) = ((0..n).collect::<Vec<_>>(), vec![1usize; n]);
    let find = |par: &mut [usize], mut x: usize| { while par[x] != x { par[x] = par[par[x]]; x = par[x]; } x };
    for i in 0..n { for j in (i + 1)..n { let (ra, rb) = (find(&mut par, i), find(&mut par, j)); if ra != rb && sz[ra] + sz[rb] <= cap && linked(i, j) { par[rb] = ra; sz[ra] += sz[rb]; } } }
    let mut comps: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n { comps.entry(find(&mut par, i)).or_default().push(i); }
    let mut out: Vec<Vec<usize>> = comps.into_values().filter(|c| c.len() >= 2).collect();
    out.sort_by_key(|c| c[0]); out
}

fn compute_triage_clusters_uncached(hive: &Hive) -> Vec<Value> {
    #[cfg(test)]
    { *TRIAGE_COMPUTE_COUNTS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).entry(cache_key(hive)).or_insert(0) += 1; }
    let ((_, acked), (backend, model_id, _)) = (load_acked(hive), embeddings::active_embedder_info(&hive.db));
    let is_onnx = backend == "onnx-minilm" || model_id == embeddings::MINILM_MODEL_ID;
    let (sim_t, rule_stored, mem_stored) = (if is_onnx { 0.72f32 } else { 0.78f32 }, embeddings::cached_entity_vectors(&hive.db, ENTITY_RULE, &model_id), embeddings::cached_entity_vectors(&hive.db, ENTITY_MEMORY, &model_id));
    // Never run synchronous CPU ONNX inference inside HTTP handlers: reuse pre-computed `semantic_embeddings` rows.
    let fast_emb = (!is_onnx).then(|| hive.db.embeddings.embedder());
    let (mut clusters, mut claimed) = (Vec::new(), HashSet::<i64>::new());
    let rules = hive.db.all("select id, text, coalesce(quote,'') as quote, coalesce(scope,'') as scope, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, coalesce(acks,0) as acks, coalesce(exposures,hits,0) as exposures, coalesce(overrides,0) as overrides from rules where active=1 and coalesce(archived_at,0)=0 and coalesce(code,'')='' order by id asc limit 240", &[]);
    let r_meta: Vec<_> = rules.iter().map(|r| {
        let (id, txt) = (r["id"].as_i64().unwrap_or(0), s(&r["text"]));
        let vec = rule_stored.get(&format!("rule:{id}")).cloned().or_else(|| fast_emb.as_ref().map(|e| { let q = e.embed_quantized(&txt); (q.scale, q.bytes) }));
        (s(&r["scope"]).trim().to_ascii_lowercase(), norm_rule_key(&txt), content_words(&txt), vec)
    }).collect();
    for comp in group_indices(rules.len(), 6, |i, j| {
        let ((sa, na, wa, va), (sb, nb, wb, vb)) = (&r_meta[i], &r_meta[j]);
        (sa.is_empty() || sb.is_empty() || sa == sb) && ((!na.is_empty() && na == nb) || prose_tokens_overlap(wa, wb) || matches!((va, vb), (Some((sca, ba)), Some((scb, bb))) if ba.len() == bb.len() && !ba.is_empty() && cosine_i8_unit(ba, *sca, bb, *scb) >= sim_t))
    }) {
        let mut ids: Vec<i64> = comp.iter().filter_map(|&i| rules[i]["id"].as_i64()).collect(); ids.sort();
        let cid = format!("rule:dup:{}", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
        if acked.contains(&cid) { continue; }
        claimed.extend(&ids);
        let pi = *comp.iter().max_by_key(|&&i| (!s(&rules[i]["check_cmd"]).trim().is_empty() || !s(&rules[i]["when_json"]).trim().is_empty(), rules[i]["acks"].as_i64().unwrap_or(0), s(&rules[i]["text"]).len(), rules[i]["id"].as_i64().unwrap_or(0))).unwrap_or(&comp[0]);
        let (ptxt, pscope) = (s(&rules[pi]["text"]), comp.iter().map(|&i| s(&rules[i]["scope"]).trim().to_string()).find(|sc| !sc.is_empty()).unwrap_or_default());
        let items: Vec<Value> = comp.iter().map(|&i| json!({"id":rules[i]["id"],"text":rules[i]["text"],"scope":rules[i]["scope"],"acks":rules[i]["acks"],"exposures":rules[i]["exposures"],"entity_kind":"rule"})).collect();
        clusters.push(json!({"id":cid,"cluster_id":cid,"entity_kind":"rule","kind":"duplicate_rules","title":short(&ptxt,72),"reason":"Near-duplicate active rules","recommended_action":"merge_keep_primary","merged_text":ptxt,"proposed_text":ptxt,"scope":pscope,"proposed_scope":pscope,"items":items}));
    }
    let projects = crate::db::project_paths(&hive.db);
    for r in &rules {
        let (id, txt, sc, ov, exp) = (r["id"].as_i64().unwrap_or(0), s(&r["text"]), s(&r["scope"]), r["overrides"].as_i64().unwrap_or(0), r["exposures"].as_i64().unwrap_or(0));
        if id <= 0 || claimed.contains(&id) { continue; }
        if sc.trim().is_empty() && !projects.is_empty() {
            if let Some((slug, path, why)) = manager::detect_rule_scope_target(&txt, &s(&r["quote"]), &projects) {
                let cid = format!("rule:scope:{id}");
                if !acked.contains(&cid) {
                    claimed.insert(id);
                    let target = if !slug.is_empty() { format!("project:{slug}") } else { format!("folder:{path}") };
                    clusters.push(json!({"id":cid,"cluster_id":cid,"entity_kind":"rule","kind":"overly_global","title":short(&txt,72),"reason":format!("Global rule {why}"),"recommended_action":"narrow_scope","merged_text":txt,"proposed_text":txt,"scope":target,"proposed_scope":target,"items":[{"id":id,"text":txt,"scope":"","acks":r["acks"],"exposures":exp,"entity_kind":"rule"}]}));
                    continue;
                }
            }
        }
        if rules_ops::rule_is_noisy(exp.max(1), ov) {
            let cid = format!("rule:noisy:{id}");
            if !acked.contains(&cid) {
                clusters.push(json!({"id":cid,"cluster_id":cid,"entity_kind":"rule","kind":"high_override","title":short(&txt,72),"reason":format!("Overridden {ov} times — refine or archive"),"recommended_action":"archive_all","merged_text":txt,"proposed_text":txt,"scope":sc,"proposed_scope":sc,"items":[{"id":id,"text":txt,"scope":sc,"acks":r["acks"],"exposures":exp,"overrides":ov,"entity_kind":"rule"}]}));
            }
        }
    }
    let mems = hive.db.all("select id, tier, key, title, value, coalesce(acks,0) as acks, coalesce(exposures,0) as exposures from memory where tier in ('profile','playbook') and coalesce(archived_at,0)=0 and key!='chat.selection' order by id asc limit 180", &[]);
    let m_meta: Vec<_> = mems.iter().map(|m| {
        let (id, t) = (m["id"].as_i64().unwrap_or(0), format!("{} {} {}", s(&m["key"]), s(&m["title"]), s(&m["value"])));
        let vec = mem_stored.get(&format!("mem:{id}")).cloned().or_else(|| fast_emb.as_ref().map(|e| { let q = e.embed_quantized(&t); (q.scale, q.bytes) }));
        (s(&m["tier"]), content_words(&t), vec)
    }).collect();
    for comp in group_indices(mems.len(), 6, |i, j| {
        let ((ta, wa, va), (tb, wb, vb)) = (&m_meta[i], &m_meta[j]);
        ta == tb && (prose_tokens_overlap(wa, wb) || matches!((va, vb), (Some((sca, ba)), Some((scb, bb))) if ba.len() == bb.len() && !ba.is_empty() && cosine_i8_unit(ba, *sca, bb, *scb) >= sim_t))
    }) {
        let mut ids: Vec<i64> = comp.iter().filter_map(|&i| mems[i]["id"].as_i64()).collect(); ids.sort();
        let cid = format!("mem:dup:{}", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
        if acked.contains(&cid) { continue; }
        let pi = *comp.iter().max_by_key(|&&i| (mems[i]["acks"].as_i64().unwrap_or(0), s(&mems[i]["value"]).len(), mems[i]["id"].as_i64().unwrap_or(0))).unwrap_or(&comp[0]);
        let pval = s(&mems[pi]["value"]);
        let items: Vec<Value> = comp.iter().map(|&i| json!({"id":mems[i]["id"],"text":format!("{}: {}", s(&mems[i]["key"]), s(&mems[i]["value"])),"key":mems[i]["key"],"value":mems[i]["value"],"scope":"","acks":mems[i]["acks"],"exposures":mems[i]["exposures"],"entity_kind":"memory"})).collect();
        clusters.push(json!({"id":cid,"cluster_id":cid,"entity_kind":"memory","kind":"duplicate_memories","title":short(&s(&mems[pi]["key"]),72),"reason":"Near-duplicate active memories","recommended_action":"merge_keep_primary","merged_text":pval,"proposed_text":pval,"scope":"","proposed_scope":"","items":items}));
    }
    clusters.truncate(25); clusters
}

fn cached_triage_clusters(hive: &Hive) -> Arc<Vec<Value>> {
    let (key, ver, cache, fp) = (cache_key(hive), hive.state_ver(), TRIAGE_CACHE.get_or_init(|| Mutex::new(HashMap::new())), triage_fingerprint(hive));
    if let Ok(mut g) = cache.lock() { if let Some(hit) = g.get_mut(&key).filter(|h| h.fingerprint == fp) { hit.state_ver = ver; return Arc::clone(&hit.clusters); } }
    let _guard = TRIAGE_BUILD_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
    let (ver, fp) = (hive.state_ver(), triage_fingerprint(hive));
    if let Ok(mut g) = cache.lock() { if let Some(hit) = g.get_mut(&key).filter(|h| h.fingerprint == fp) { hit.state_ver = ver; return Arc::clone(&hit.clusters); } }
    let clusters = Arc::new(compute_triage_clusters_uncached(hive));
    if let Ok(mut g) = cache.lock() { if g.len() >= 32 { g.clear(); } g.insert(key, TriageCacheEntry { state_ver: ver, fingerprint: fp, clusters: Arc::clone(&clusters) }); }
    clusters
}

pub fn compute_triage_clusters(hive: &Hive) -> Vec<Value> { cached_triage_clusters(hive).as_ref().clone() }
pub fn count_triage_clusters(hive: &Hive) -> usize {
    let (key, ver, cache) = (cache_key(hive), hive.state_ver(), TRIAGE_CACHE.get_or_init(|| Mutex::new(HashMap::new())));
    if let Ok(g) = cache.lock() { if let Some(hit) = g.get(&key).filter(|h| h.state_ver == ver && hive.state.join("hive.db").is_file()) { return hit.clusters.len(); } }
    cached_triage_clusters(hive).len()
}

pub fn triage_payload(hive: &Hive) -> Value { let c = compute_triage_clusters(hive); json!({"clusters": c, "triage_clusters": c, "total": c.len()}) }

pub fn resolve_triage_cluster(hive: &Hive, body: &Value) -> Result<Value, String> {
    let cid = { let a = s(&body["cluster_id"]); if !a.trim().is_empty() { a } else { s(&body["id"]) } };
    let act = match { let a = s(&body["action"]); if !a.trim().is_empty() { a } else { s(&body["choice"]) } }.trim().to_ascii_lowercase().as_str() {
        "merge" | "merge_keep_primary" => "merge_keep_primary", "narrow" | "narrow_scope" => "narrow_scope",
        "keep" | "keep_all" | "confirm_all" | "dismiss" => "confirm_all", "archive" | "archive_all" => "archive_all",
        other => return Err(format!("Unknown triage action '{other}' (use merge|narrow|keep|archive).")),
    };
    let is_mem = s(&body["entity_kind"]).eq_ignore_ascii_case("memory") || cid.starts_with("mem:");
    let mut ids: Vec<i64> = body["member_ids"].as_array().or_else(|| body["rule_ids"].as_array()).into_iter().flatten().filter_map(Value::as_i64).filter(|&n| n > 0).collect();
    if ids.is_empty() { if let Some(tail) = cid.rsplit(':').next() { ids = tail.split(',').filter_map(|p| p.trim().parse::<i64>().ok()).filter(|&n| n > 0).collect(); } }
    if ids.is_empty() && act != "confirm_all" { return Err("Give non-empty `member_ids` or `rule_ids`.".into()); }
    let (prim, txt, scope_opt, ts) = (body["primary_id"].as_i64().filter(|n| ids.contains(n)).unwrap_or_else(|| ids.first().copied().unwrap_or(0)), { let a = s(&body["merged_text"]); if !a.trim().is_empty() { a } else { s(&body["text"]) } }.trim().to_string(), body.get("scope").and_then(Value::as_str), now());
    let reindex_rule = |rid: i64| { if let Some(rr) = hive.db.get("select * from rules where id=?", args!(rid)) { embeddings::index_rule_row(&hive.db, &rr); } };
    match act {
        "confirm_all" => save_acked(hive, &cid),
        "narrow_scope" => {
            if !is_mem { let sc = ops::validate_scope(hive, scope_opt.unwrap_or(""))?; for &rid in &ids { hive.db.run("update rules set scope=?, at=? where id=? and active=1", args!(sc.as_str(), ts, rid)); reindex_rule(rid); } }
            save_acked(hive, &cid);
        }
        "merge_keep_primary" => {
            if is_mem {
                if !txt.is_empty() { let _ = crate::memory::update_entry(&hive.db, prim, &json!({"value": txt})); }
                for &mid in ids.iter().filter(|&&x| x != prim) { let _ = crate::memory::archive_row(&hive.db, mid, prim, "triage cluster merged"); }
            } else {
                let sc = match scope_opt { Some(raw) => Some(ops::validate_scope(hive, raw)?), None => None };
                if !txt.is_empty() || sc.is_some() { hive.db.run("update rules set text=case when ?!='' then ? else text end, scope=case when ?=1 then ? else scope end, at=? where id=? and active=1", args!(txt.as_str(), txt.as_str(), i64::from(sc.is_some()), sc.as_deref().unwrap_or(""), ts, prim)); reindex_rule(prim); }
                for &rid in ids.iter().filter(|&&x| x != prim) { hive.db.run("update rules set active=0, status='archived', archived_at=?, superseded_by=? where id=?", args!(ts, prim, rid)); reindex_rule(rid); }
            }
            save_acked(hive, &cid); manager::prune_stale_decisions(hive);
        }
        "archive_all" => {
            for &id in &ids { if is_mem { let _ = crate::memory::archive_row(&hive.db, id, 0, "triage cluster archived"); } else { hive.db.run("update rules set active=0, status='archived', archived_at=? where id=?", args!(ts, id)); reindex_rule(id); } }
            manager::prune_stale_decisions(hive);
        }
        _ => {}
    }
    hive.bump();
    Ok(json!({"ok":true,"cluster_id":cid,"action":act,"entity_kind":if is_mem{"memory"}else{"rule"},"affected":ids.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn triage_clusters_group_duplicates_scope_noisy_and_resolve_reversibly() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('demo-app','Demo App','','[]','active','/Users/you/demo-app',1)", &[]);
        let r1 = hive.db.run("insert into rules(text,quote,scope,acks,at,active,status) values('Always run local cargo tests before pushing code','run tests','project:demo-app',2,10,1,'active')", &[]);
        let r2 = hive.db.run("insert into rules(text,quote,scope,acks,at,active,status) values('Always run local cargo tests before pushing changes','run tests','project:demo-app',0,11,1,'active')", &[]);
        let r_glob = hive.db.run("insert into rules(text,quote,scope,at,active,status) values('Bind Cmd+Shift+P to open demo-app sidebar panel','sidebar hotkey','',12,1,'active')", &[]);
        let r_noisy = hive.db.run("insert into rules(text,quote,scope,hits,overrides,at,active,status) values('Avoid automatic retries on slow endpoints','no retries','project:demo-app',2,3,13,1,'active')", &[]);
        let m1 = hive.db.run("insert into memory(tier,key,title,value,updated) values('profile','travel_seat_pref','Flight seat','Always pick window seat near front of cabin',10)", &[]);
        let m2 = hive.db.run("insert into memory(tier,key,title,value,updated) values('profile','flight_seat_pref','Flight seat','Always pick window seat near front of cabin please',11)", &[]);
        let cl = compute_triage_clusters(&hive);
        assert!(cl.iter().any(|c| c["kind"] == "duplicate_rules" && c["items"].as_array().unwrap().len() == 2) && cl.iter().any(|c| c["kind"] == "overly_global" && c["items"][0]["id"] == r_glob) && cl.iter().any(|c| c["kind"] == "high_override" && c["items"][0]["id"] == r_noisy) && cl.iter().any(|c| c["kind"] == "duplicate_memories" && c["items"].as_array().unwrap().len() == 2));
        let dup_c = cl.iter().find(|c| c["kind"] == "duplicate_rules").unwrap();
        resolve_triage_cluster(&hive, &json!({"cluster_id": dup_c["id"], "action": "merge", "rule_ids": [r1, r2], "merged_text": "Always run local cargo tests before pushing", "scope": "project:demo-app"})).unwrap();
        assert_eq!(hive.db.get("select status from rules where id=?", args!(r2)).unwrap()["status"], json!("archived"));
        manager::restore_item(&hive, "rule", r2).unwrap();
        assert_eq!(hive.db.get("select status from rules where id=?", args!(r2)).unwrap()["status"], json!("active"));
        let glob_c = cl.iter().find(|c| c["kind"] == "overly_global").unwrap();
        resolve_triage_cluster(&hive, &json!({"cluster_id": glob_c["id"], "action": "keep", "rule_ids": [r_glob]})).unwrap();
        assert!(!compute_triage_clusters(&hive).iter().any(|c| c["id"] == glob_c["id"]));
        let mem_c = cl.iter().find(|c| c["kind"] == "duplicate_memories").unwrap();
        resolve_triage_cluster(&hive, &json!({"cluster_id": mem_c["id"], "action": "merge", "rule_ids": [m1, m2], "merged_text": "Prefer window seat near front"})).unwrap();
        assert!(hive.db.get("select archived_at from memory where id=?", args!(m2)).unwrap()["archived_at"].as_i64().unwrap() > 0);
    }
}
