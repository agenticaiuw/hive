//! Rule scoping, repo `rules.json` loading, hydration, and duplicate/noise predicates.

use crate::db::{ops::resolve_project_db, scope_applies, Db};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::path::Path;

fn scope_rank(scope: &str) -> u8 {
    ["site:", "app:", "folder:", "project:", "node:"].iter().position(|p| scope.trim().starts_with(p)).unwrap_or(5) as u8
}

pub fn is_duplicate_rule(a: &str, b: &str) -> bool {
    let norm = |t: &str| t.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let (na, nb) = (norm(a), norm(b));
    !na.is_empty() && na == nb
}

pub fn rule_is_noisy(hits: i64, overrides: i64) -> bool {
    let (h, o) = (hits.max(0), overrides.max(0));
    o >= 2 && o.saturating_mul(100) / (h.max(1) + o) >= 15
}

pub fn hydrate_rule(mut r: Value) -> Value {
    let (h, o, acks) = (r["hits"].as_i64().unwrap_or(0), r["overrides"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0));
    let exp = r["exposures"].as_i64().unwrap_or(0).max(h);
    let mode = hive_protocol::rules::infer_enforcement_mode(&s(&r["text"]), &s(&r["enforcement_mode"])).to_string();
    let u = (((acks.max(0) as f64 + 1.0) / (exp.max(0) as f64 + 5.0)) * 100.0).round() / 100.0;
    let st = {
        let raw = s(&r["status"]);
        if !raw.trim().is_empty() { raw }
        else if r["active"].as_i64().unwrap_or(1) == 1 { "active".into() }
        else if r["archived_at"].as_i64().unwrap_or(0) > 0 { "archived".into() }
        else { "active".into() }
    };
    for (k, v) in [("overrides", json!(o)), ("exposures", json!(exp)), ("acks", json!(acks)), ("enforcement_mode", json!(mode)), ("utility", json!(u)), ("unused_noise", json!(false)), ("noisy", json!(rule_is_noisy(exp.max(acks).max(1), o))), ("status", json!(st))] {
        r[k] = v;
    }
    if let Ok(dr) = serde_json::from_str::<Value>(&s(&r["dry_run_json"])) {
        if dr.is_object() { r["dry_run"] = dr; }
    }
    r
}

fn load_shared_rules(db: &Db, folder: &str) -> Vec<Value> {
    let dir = Path::new(folder.trim());
    let primary = dir.join("rules.json");
    let p = if primary.is_file() { primary } else { dir.join(".hive-rules.json") };
    let Ok(meta) = std::fs::metadata(&p) else { return vec![] };
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    if let Some((cached_mt, cached)) = db.hive_rules_cache.lock().unwrap().get(&p) {
        if *cached_mt == mtime { return cached.clone(); }
    }
    let parsed: Vec<Value> = std::fs::read_to_string(&p).ok().and_then(|raw| serde_json::from_str::<Value>(&raw).ok()).map(|v| {
        if let Some(arr) = v["rules"].as_array() {
            arr.iter().map(|r| {
                let txt = if !s(&r["summary"]).is_empty() { s(&r["summary"]) } else { s(&r["text"]) };
                let cmd = if !s(&r["check"]["cmd"]).is_empty() { s(&r["check"]["cmd"]) } else { s(&r["check_cmd"]) };
                json!({
                    "id_slug": s(&r["id"]), "text": txt, "scope": s(&r["scope"]), "check_cmd": cmd,
                    "when": r["when"].clone(), "when_json": s(&r["when_json"]),
                    "verifier_kind": s(&r["check"]["kind"]),
                    "verifier_config": if r["check"].is_object() { r["check"].to_string() } else { String::new() }
                })
            }).collect()
        } else if let Some(arr) = v.as_array() {
            arr.clone()
        } else {
            vec![]
        }
    }).unwrap_or_default();
    let mut cache = db.hive_rules_cache.lock().unwrap();
    if cache.len() >= 64 { cache.clear(); }
    cache.insert(p, (mtime, parsed.clone()));
    parsed
}

pub fn rules_for(db: &Db, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> Vec<Value> {
    let resolved_proj = resolve_project_db(db, folder, project);
    let folder_proj = hive_protocol::infer_project(folder);
    let eff_proj = if !resolved_proj.is_empty() { resolved_proj } else { folder_proj.clone() };
    let projects = crate::db::project_paths(db);
    let proj_path = (!eff_proj.is_empty()).then(|| projects.iter().find(|(sl, _)| sl.eq_ignore_ascii_case(&eff_proj)).map(|(_, p)| p.clone())).flatten().unwrap_or_default();
    let folder_canon_proj = hive_protocol::rules::canonical_project_scope_from_folder(folder, &projects)
        .and_then(|s| s.strip_prefix("project:").map(String::from))
        .unwrap_or_default();
    let mut rows: Vec<Value> = db
        .all("select id, text, scope, code, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, coalesce(hits,0) as hits, coalesce(fails,0) as fails, coalesce(last_hit,0) as last_hit, coalesce(overrides,0) as overrides, coalesce(exposures,0) as exposures, coalesce(acks,0) as acks, coalesce(last_ack,0) as last_ack, coalesce(enforcement_mode,'') as enforcement_mode, coalesce(verifier_kind,'') as verifier_kind, coalesce(verifier_config,'') as verifier_config, coalesce(rationale,'') as rationale, coalesce(origin_task_id,0) as origin_task_id, coalesce(failure_mode,'') as failure_mode, coalesce(tradeoff,'') as tradeoff, coalesce(namespace,'') as namespace, coalesce(source_kind,'') as source_kind, coalesce(source_url,'') as source_url, coalesce(source_quote,'') as source_quote from rules where active=1 order by id", &[])
        .into_iter()
        .filter(|r| {
            let sc = r["scope"].as_str().unwrap_or("");
            if scope_applies(sc, nodes, site, app, folder, &eff_proj) { return true; }
            if let Some(ps) = sc.strip_prefix("project:") {
                let pt = ps.trim();
                return (!folder_proj.is_empty() && pt.eq_ignore_ascii_case(&folder_proj))
                    || (!folder_canon_proj.is_empty() && pt.eq_ignore_ascii_case(&folder_canon_proj));
            }
            if let Some(v) = sc.strip_prefix("folder:") {
                if !proj_path.is_empty() && crate::db::folder_matches(&proj_path, v) { return true; }
                let rule_proj = hive_protocol::rules::canonical_project_scope_from_folder(v, &projects)
                    .and_then(|s| s.strip_prefix("project:").map(String::from))
                    .unwrap_or_else(|| hive_protocol::infer_project(v));
                if !rule_proj.is_empty()
                    && ((!eff_proj.is_empty() && rule_proj.eq_ignore_ascii_case(&eff_proj))
                        || (!folder_proj.is_empty() && rule_proj.eq_ignore_ascii_case(&folder_proj))
                        || (!folder_canon_proj.is_empty() && rule_proj.eq_ignore_ascii_case(&folder_canon_proj)))
                {
                    return true;
                }
            }
            false
        })
        .map(hydrate_rule)
        .collect();
    if !folder.trim().is_empty() {
        for (i, item) in load_shared_rules(db, folder).into_iter().enumerate() {
            let txt = s(&item["text"]);
            if txt.trim().is_empty() || rows.iter().any(|r| is_duplicate_rule(&s(&r["text"]), &txt)) { continue; }
            let sc = { let v = s(&item["scope"]); if v.is_empty() { format!("folder:{}", folder.trim()) } else { v } };
            let wj = if item["when"].is_object() { item["when"].to_string() } else { s(&item["when_json"]) };
            rows.push(hydrate_rule(json!({
                "id": -(i as i64 + 1), "text": txt, "scope": sc, "code": Value::Null,
                "check_cmd": s(&item["check_cmd"]), "when_json": wj, "hits": 0, "fails": 0, "last_hit": 0, "overrides": 0, "shared": true
            })));
        }
    }
    rows.sort_by_key(|r| (scope_rank(r["scope"].as_str().unwrap_or("")), r["scope"].as_str().unwrap_or("").to_string(), r["id"].as_i64().unwrap_or(0)));
    rows
}

pub(super) fn quote_requests_global(quote: &str) -> bool {
    let low = quote.to_ascii_lowercase();
    let has_word = low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "global" | "globally" | "everywhere"));
    let code_term = ["global variable", "global state", "global css", "global style", "global hotkey", "global shortcut"].iter().any(|p| low.contains(p));
    (has_word && !code_term) || ["all projects", "every project", "across all", "every repo", "all repos", "across projects"].iter().any(|p| low.contains(p))
}

fn canonicalize_scratch_folder(raw: &str, projects: &[(String, String)], repo: Option<&Path>) -> Result<String, String> {
    let clean = raw.trim().trim_end_matches(&['/', '\\'][..]);
    if clean.is_empty() { return Ok(String::new()); }
    let (norm, low) = (clean.replace('\\', "/"), clean.replace('\\', "/").to_ascii_lowercase());
    if low.contains("/.gemini/antigravity/brain") {
        return Err("Refusing ephemeral scratch directory scope: scope durable rules to a project/repo root (`folder:<repo>`) or global (`\"\"`).".into());
    }
    if !low.split('/').any(|s| s == "scratch" || s.starts_with("scratch-workspaces")) { return Ok(clean.into()); }
    let cnorm = hive_protocol::canonical_folder(clean);
    let mut ancestors: Vec<String> = projects.iter().map(|(_, p)| hive_protocol::canonical_folder(p)).chain(repo.map(|p| hive_protocol::canonical_folder(&p.to_string_lossy()))).filter(|p| !p.is_empty() && !p.to_ascii_lowercase().split('/').any(|s| s == "scratch")).collect();
    ancestors.sort_by_key(|p| std::cmp::Reverse(p.len()));
    if let Some(anc) = ancestors.into_iter().find(|a| { let an = a.replace('\\', "/"); cnorm == an || cnorm.strip_prefix(&an).is_some_and(|r| r.starts_with('/')) }) {
        return Ok(anc);
    }
    let parts: Vec<&str> = norm.split('/').collect();
    if let Some(pos) = parts.iter().position(|s| s.eq_ignore_ascii_case("scratch") || s.to_ascii_lowercase().starts_with("scratch-workspaces")) {
        let parent = parts[..pos].join("/");
        let plow = parent.to_ascii_lowercase();
        if !parent.is_empty() && parent != "/" && parent != "." && !["/tmp", "/private/tmp", "/var/tmp", "/var", "/var/folders"].iter().any(|ep| plow == *ep || plow.starts_with(&format!("{ep}/"))) {
            let cp = hive_protocol::canonical_folder(&parent);
            return Ok(if cp.is_empty() { parent } else { cp });
        }
    }
    Err("Refusing ephemeral scratch directory scope: scope durable rules to a project/repo root (`folder:<repo>`) or global (`\"\"`).".into())
}

pub fn resolve_rule_scope(requested_scope: &str, folder: &str, quote: &str, owner_confirmed_global: bool) -> (String, Option<String>) {
    let req = requested_scope.trim();
    if !req.is_empty() { return (req.into(), None); }
    let canon = hive_protocol::canonical_folder(&canonicalize_scratch_folder(folder, &[], None).unwrap_or_default());
    if canon.is_empty() || owner_confirmed_global || quote_requests_global(quote) { return (String::new(), None); }
    let scoped = hive_protocol::rules::canonical_project_scope_from_folder(&canon, &[]).unwrap_or_else(|| format!("folder:{canon}"));
    (scoped.clone(), Some(format!("Scoped to {scoped} (not global); confirm with owner via ask_owner and pass owner_confirmed_global=true only if it applies across all projects.")))
}

pub(crate) fn validate_scope(db: &Db, repo: Option<&Path>, scope: &str) -> Result<String, String> {
    let projects = crate::db::project_paths(db);
    let mut eff = scope.trim().to_string();
    if let Some(f) = eff.strip_prefix("folder:") { eff = format!("folder:{}", canonicalize_scratch_folder(f, &projects, repo)?); }
    hive_protocol::rules::canonical_scope_with_projects(&eff, &projects, &[])
}
