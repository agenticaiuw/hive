//! Rule CRUD, repo `rules.json` loading, exposure/ack telemetry, and usage attribution.
use crate::{
    db::{now, ops::{resolve_project, Actor}, scope_applies},
    hive::Hive,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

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
    let st = { let raw = s(&r["status"]); if !raw.trim().is_empty() { raw } else if r["active"].as_i64().unwrap_or(1) == 1 { "active".into() } else if r["archived_at"].as_i64().unwrap_or(0) > 0 { "archived".into() } else { "active".into() } };
    for (k, v) in [("overrides", json!(o)), ("exposures", json!(exp)), ("acks", json!(acks)), ("enforcement_mode", json!(mode)), ("utility", json!(u)), ("unused_noise", json!(false)), ("noisy", json!(rule_is_noisy(exp.max(acks).max(1), o))), ("status", json!(st))] { r[k] = v; }
    if let Ok(dr) = serde_json::from_str::<Value>(&s(&r["dry_run_json"])) { if dr.is_object() { r["dry_run"] = dr; } }
    r
}

pub fn override_rule(hive: &Hive, id: i64) -> Result<Value, String> {
    let row = hive.db.get(
        "update rules set overrides=coalesce(overrides,0)+1 where id=? and active=1 returning id, coalesce(hits,0) as hits, coalesce(overrides,0) as overrides",
        args!(id),
    ).ok_or_else(|| format!("No active rule R{id}."))?;
    let (hits, overrides) = (row["hits"].as_i64().unwrap_or(0), row["overrides"].as_i64().unwrap_or(0));
    hive.bump();
    Ok(json!({"ok": true, "id": id, "overrides": overrides, "noisy": rule_is_noisy(hits, overrides)}))
}

fn load_shared_rules(hive: &Hive, folder: &str) -> Vec<Value> {
    let dir = std::path::Path::new(folder.trim());
    let primary = dir.join("rules.json");
    let p = if primary.is_file() { primary } else { dir.join(".hive-rules.json") };
    let Ok(meta) = std::fs::metadata(&p) else { return vec![] };
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    if let Some((cached_mt, cached)) = hive.hive_rules_cache.lock().unwrap().get(&p) {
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
                    "verifier_kind": s(&r["check"]["kind"]), "verifier_config": if r["check"].is_object() { r["check"].to_string() } else { String::new() }
                })
            }).collect()
        } else if let Some(arr) = v.as_array() {
            arr.clone()
        } else { vec![] }
    }).unwrap_or_default();
    let mut cache = hive.hive_rules_cache.lock().unwrap();
    if cache.len() >= 64 { cache.clear(); }
    cache.insert(p, (mtime, parsed.clone()));
    parsed
}

pub fn rules_for(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> Vec<Value> {
    let resolved_proj = resolve_project(hive, folder, project);
    let folder_proj = hive_protocol::infer_project(folder);
    let eff_proj = if !resolved_proj.is_empty() { resolved_proj } else { folder_proj.clone() };
    let projects = crate::db::project_paths(&hive.db);
    let proj_path = (!eff_proj.is_empty()).then(|| projects.iter().find(|(sl, _)| sl.eq_ignore_ascii_case(&eff_proj)).map(|(_, p)| p.clone())).flatten().unwrap_or_default();
    let folder_canon_proj = hive_protocol::rules::canonical_project_scope_from_folder(folder, &projects)
        .and_then(|s| s.strip_prefix("project:").map(String::from))
        .unwrap_or_default();
    let mut rows: Vec<Value> = hive.db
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
    // Teammate-shared repo rules: optional tracked `rules.json` / `.hive-rules.json` merges alongside personal rules.
    if !folder.trim().is_empty() {
        for (i, item) in load_shared_rules(hive, folder).into_iter().enumerate() {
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

fn quote_requests_global(quote: &str) -> bool {
    let low = quote.to_ascii_lowercase();
    let has_word = low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "global" | "globally" | "everywhere"));
    let code_term = ["global variable", "global state", "global css", "global style", "global hotkey", "global shortcut"].iter().any(|p| low.contains(p));
    (has_word && !code_term) || ["all projects", "every project", "across all", "every repo", "all repos", "across projects"].iter().any(|p| low.contains(p))
}
fn canonicalize_scratch_folder(raw: &str, projects: &[(String, String)], repo: Option<&std::path::Path>) -> Result<String, String> {
    let clean = raw.trim().trim_end_matches(&['/', '\\'][..]);
    if clean.is_empty() { return Ok(String::new()); }
    let (norm, low) = (clean.replace('\\', "/"), clean.replace('\\', "/").to_ascii_lowercase());
    if low.contains("/.gemini/antigravity/brain") { return Err("Refusing ephemeral scratch directory scope: scope durable rules to a project/repo root (`folder:<repo>`) or global (`\"\"`).".into()); }
    if !low.split('/').any(|s| s == "scratch" || s.starts_with("scratch-workspaces")) { return Ok(clean.into()); }
    let cnorm = hive_protocol::canonical_folder(clean);
    let mut ancestors: Vec<String> = projects.iter().map(|(_, p)| hive_protocol::canonical_folder(p)).chain(repo.map(|p| hive_protocol::canonical_folder(&p.to_string_lossy()))).filter(|p| !p.is_empty() && !p.to_ascii_lowercase().split('/').any(|s| s == "scratch")).collect();
    ancestors.sort_by_key(|p| std::cmp::Reverse(p.len()));
    if let Some(anc) = ancestors.into_iter().find(|a| { let an = a.replace('\\', "/"); cnorm == an || cnorm.strip_prefix(&an).is_some_and(|r| r.starts_with('/')) }) { return Ok(anc); }
    let parts: Vec<&str> = norm.split('/').collect();
    if let Some(pos) = parts.iter().position(|s| s.eq_ignore_ascii_case("scratch") || s.to_ascii_lowercase().starts_with("scratch-workspaces")) {
        let parent = parts[..pos].join("/");
        let plow = parent.to_ascii_lowercase();
        if !parent.is_empty() && parent != "/" && parent != "." && !["/tmp", "/private/tmp", "/var/tmp", "/var", "/var/folders"].iter().any(|ep| plow == *ep || plow.starts_with(&format!("{ep}/"))) {
            let cp = hive_protocol::canonical_folder(&parent); return Ok(if cp.is_empty() { parent } else { cp });
        }
    }
    Err("Refusing ephemeral scratch directory scope: scope durable rules to a project/repo root (`folder:<repo>`) or global (`\"\"`).".into())
}
pub fn resolve_rule_scope(requested_scope: &str, folder: &str, quote: &str, owner_confirmed_global: bool) -> (String, Option<String>) {
    let req = requested_scope.trim();
    if !req.is_empty() { return (req.into(), None); }
    let canon = hive_protocol::canonical_folder(&canonicalize_scratch_folder(folder, &[], None).unwrap_or_default());
    if canon.is_empty() || owner_confirmed_global || quote_requests_global(quote) { return (String::new(), None); }
    let scoped = hive_protocol::rules::canonical_project_scope_from_folder(&canon, &[])
        .unwrap_or_else(|| format!("folder:{canon}"));
    (scoped.clone(), Some(format!("Scoped to {scoped} (not global); confirm with owner via ask_owner and pass owner_confirmed_global=true only if it applies across all projects.")))
}
pub(crate) fn validate_scope(hive: &Hive, scope: &str) -> Result<String, String> {
    let projects = crate::db::project_paths(&hive.db);
    let mut eff = scope.trim().to_string();
    if let Some(f) = eff.strip_prefix("folder:") { eff = format!("folder:{}", canonicalize_scratch_folder(f, &projects, hive.repo.as_deref())?); }
    hive_protocol::rules::canonical_scope_with_projects(&eff, &projects, &[])
}
#[derive(Default, Clone, Copy)]
pub struct RuleRationale<'a> {
    pub rationale: &'a str,
    pub failure_mode: &'a str,
    pub tradeoff: &'a str,
    pub synthesis_note: &'a str,
    pub origin_task_id: i64,
    pub namespace: &'a str,
    pub source_kind: &'a str,
    pub source_url: &'a str,
    pub source_quote: &'a str,
    pub enforce_provenance: bool,
    pub allow_downgrade: bool,
}

fn collect_owner_prompt_corpus(hive: &Hive, task_id: i64, replaces: i64, include_global: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |txt: String| {
        let t = txt.trim();
        if !t.is_empty() { out.push(t.to_string()); }
    };
    if task_id > 0 {
        if let Some(t) = hive.db.get("select request_id, coalesce(thread_root_id,0) as thread_root_id, coalesce(quote,'') as quote, coalesce(mode,'') as mode from tasks where id=?", args!(task_id)) {
            let (rid, root_id) = (t["request_id"].as_i64().unwrap_or(0), t["thread_root_id"].as_i64().unwrap_or(0));
            if s(&t["mode"]) != "subagent" { push(s(&t["quote"])); }
            if rid > 0 {
                if let Some(r) = hive.db.get("select text, coalesce(node,'') as node, coalesce(context,'') as context from requests where id=?", args!(rid)) {
                    let node = s(&r["node"]);
                    if !node.starts_with("worker:") && !node.starts_with("monitor:") { push(s(&r["text"])); }
                    if let Ok(ctx) = serde_json::from_str::<Value>(&s(&r["context"])) {
                        let ptid = ctx["parent_task_id"].as_i64().unwrap_or(0);
                        if ptid > 0 {
                            for l in hive.db.all("select text from log where task_id=? and who='owner' order by id desc limit 80", args!(ptid)) { push(s(&l["text"])); }
                            if let Some(pr) = hive.db.get("select r.text, coalesce(r.node,'') as node from tasks t join requests r on r.id=t.request_id where t.id=?", args!(ptid)) {
                                let pnode = s(&pr["node"]);
                                if !pnode.starts_with("worker:") && !pnode.starts_with("monitor:") { push(s(&pr["text"])); }
                            }
                        }
                    }
                }
                for l in hive.db.all("select text from log where request_id=? and who='owner' order by id desc limit 80", args!(rid)) { push(s(&l["text"])); }
            }
            for l in hive.db.all("select text from log where (task_id=? or (?2>0 and task_id=?2)) and who='owner' order by id desc limit 100", args!(task_id, root_id)) { push(s(&l["text"])); }
        }
    }
    if replaces > 0 {
        if let Some(old) = hive.db.get("select coalesce(quote,'') as quote, coalesce(source_quote,'') as source_quote, coalesce(origin_task_id,0) as origin_task_id from rules where id=?", args!(replaces)) {
            push(s(&old["source_quote"]));
            push(s(&old["quote"]));
            let otid = old["origin_task_id"].as_i64().unwrap_or(0);
            if otid > 0 && otid != task_id {
                for l in hive.db.all("select text from log where task_id=? and who='owner' order by id desc limit 40", args!(otid)) { push(s(&l["text"])); }
            }
        }
    }
    if include_global {
        for l in hive.db.all("select text from log where who='owner' order by id desc limit 400", &[]) { push(s(&l["text"])); }
        for r in hive.db.all("select text from requests where coalesce(node,'') not like 'worker:%' and coalesce(node,'') not like 'monitor:%' order by id desc limit 400", &[]) { push(s(&r["text"])); }
    }
    out
}

fn verify_rule_provenance(hive: &Hive, prov: &hive_protocol::rules::NormalizedProvenance, task_id: i64, replaces: i64) -> Result<(), String> {
    if prov.source_kind == "system" { return Ok(()); }
    let local = collect_owner_prompt_corpus(hive, task_id, replaces, false);
    let matches_corpus = |corpus: &[String]| {
        if prov.source_kind == "external_reference" {
            hive_protocol::rules::external_reference_grounded_in_corpus(&prov.source_url, &prov.source_quote, corpus)
        } else {
            hive_protocol::rules::quote_grounded_in_corpus(&prov.source_quote, corpus)
        }
    };
    if !local.is_empty() && matches_corpus(&local) { return Ok(()); }
    let global = collect_owner_prompt_corpus(hive, task_id, replaces, true);
    if global.is_empty() { return Ok(()); }
    if matches_corpus(&global) { return Ok(()); }
    if prov.source_kind == "external_reference" {
        Err(format!(
            "Ungrounded external reference rule: neither `source_url` ({}) nor `source_quote` appears in this session's or historical owner prompts. Cite the exact link or verbatim words the owner actually sent.",
            prov.source_url
        ))
    } else {
        Err("Ungrounded rule quote: `source_quote`/`quote` must be a verbatim excerpt from an actual owner prompt in this session or history, or set `source_kind: \"external_reference\"` with an explicit `source_url` (https://...) attributing the linked external source.".into())
    }
}

fn rule_polarity(text: &str) -> (bool, bool) {
    let low = format!(" {} ", text.to_ascii_lowercase());
    let neg = hive_protocol::rules::infer_enforcement_mode(text, "") == "negative_guardrail"
        || ["never ", "do not ", "don't ", "ban ", "forbid", "prohibit", "stop ", "avoid ", "no "]
            .iter().any(|p| low.contains(p));
    let pos = ["allow ", "directly", "direct ", "solo", "always ", "enable ", "restore ", "permit ", "prefer ", "keep "]
        .iter().any(|p| low.contains(p));
    (neg, pos)
}

fn check_rule_reversal_conflict(hive: &Hive, scope: &str, text: &str, replaces: i64, synthesis_note: &str) -> Result<Option<i64>, String> {
    let cutoff = now().saturating_sub(30 * 86_400_000);
    let rows = hive.db.all(
        "select id, text, coalesce(quote,'') as quote, coalesce(failure_mode,'') as failure_mode, coalesce(rationale,'') as rationale, active, coalesce(archived_at,0) as archived_at, coalesce(superseded_by,0) as superseded_by from rules where lower(scope)=lower(?) and (active=1 or coalesce(archived_at,0)>=?) order by id desc",
        args!(scope, cutoff),
    );
    let new_toks = hive_protocol::rules::content_words(text);
    let (new_neg, new_pos) = rule_polarity(text);
    let mut active_conflict: Option<i64> = None;
    for r in rows {
        let oid = r["id"].as_i64().unwrap_or(0);
        let otext = s(&r["text"]);
        let is_act = r["active"].as_i64().unwrap_or(0) == 1;
        if is_act && replaces == 0 && is_duplicate_rule(&otext, text) { continue; }
        let old_toks = hive_protocol::rules::content_words(&otext);
        let inter = new_toks.iter().filter(|w| old_toks.iter().any(|ow| {
            hive_protocol::rules::word_stem_eq(ow, w)
                || (ow.len().min(w.len()) >= 6 && ow.bytes().zip(w.bytes()).take_while(|(a, b)| a == b).count() >= 5)
        })).count();
        let min_l = new_toks.len().min(old_toks.len());
        let sem_thresh = if crate::db::embeddings::active_embedder_info(&hive.db).1 == crate::db::embeddings::MINILM_MODEL_ID {
            0.38f32
        } else {
            0.46f32
        };
        let topic_hit = hive_protocol::rules::prose_tokens_overlap(&new_toks, &old_toks)
            || (min_l >= 3 && inter >= 3 && (inter as f64 / min_l as f64) >= 0.5)
            || crate::db::embeddings::text_similarity(&hive.db, text, &otext) >= sem_thresh;
        if !topic_hit && replaces != oid { continue; }
        let (old_neg, old_pos) = rule_polarity(&otext);
        let reverses = (old_neg && !new_neg && new_pos) || (new_neg && !old_neg && old_pos);
        let reverts_superseded = !is_act && r["superseded_by"].as_i64().unwrap_or(0) > 0 && is_duplicate_rule(&otext, text);
        if reverses || reverts_superseded {
            if is_act && active_conflict.is_none() { active_conflict = Some(oid); }
            if synthesis_note.trim().is_empty() {
                let fm = {
                    let f = s(&r["failure_mode"]);
                    if !f.trim().is_empty() { f } else { s(&r["rationale"]) }
                };
                let status_lbl = if is_act { "active" } else { "recently superseded (<30d)" };
                return Err(format!(
                    "Rule-reversal oscillation guard: new rule conflicts with {status_lbl} R{oid}.\n- Prior rule: {otext}\n- Prior quote: \"{}\"\n- Prior failure_mode: {}\nPass explicit `synthesis_note` explaining how the prior failure mode remains prevented{}.",
                    short(&s(&r["quote"]), 180),
                    if fm.trim().is_empty() { "(none recorded)" } else { fm.trim() },
                    if is_act && replaces == 0 { format!(" (and optionally `replaces: {oid}`)") } else { String::new() }
                ));
            }
        }
    }
    Ok(active_conflict)
}

pub fn add_rule(hive: &Hive, text: &str, quote: &str, scope: &str) -> Result<i64, String> { add_rule_replacing(hive, text, quote, scope, 0) }
pub fn add_rule_in_folder(hive: &Hive, text: &str, quote: &str, scope: &str, folder: &str, owner_confirmed_global: bool, replaces: i64) -> Result<(i64, String, Option<String>), String> {
    add_rule_in_folder_with_rationale(hive, text, quote, scope, folder, owner_confirmed_global, replaces, RuleRationale::default())
}
#[allow(clippy::too_many_arguments)]
pub fn add_rule_in_folder_with_rationale(hive: &Hive, text: &str, quote: &str, scope: &str, folder: &str, owner_confirmed_global: bool, replaces: i64, meta: RuleRationale<'_>) -> Result<(i64, String, Option<String>), String> {
    let (mut eff_scope, mut note) = resolve_rule_scope(scope, folder, quote, owner_confirmed_global);
    if eff_scope.is_empty() && scope.trim().is_empty() && !owner_confirmed_global && !quote_requests_global(quote) {
        if let Some(canon) = hive.repo.as_deref().map(|p| hive_protocol::canonical_folder(&p.to_string_lossy())).filter(|s| !s.is_empty()) {
            eff_scope = hive_protocol::rules::canonical_project_scope_from_folder(&canon, &crate::db::project_paths(&hive.db))
                .unwrap_or_else(|| format!("folder:{canon}"));
            note = Some(format!("Scoped to {eff_scope} (not global); confirm with owner via ask_owner and pass owner_confirmed_global=true only if it applies across all projects."));
        }
    }
    let saved_scope = validate_scope(hive, &eff_scope)?;
    Ok((add_rule_replacing_with_rationale(hive, text, quote, &saved_scope, replaces, meta)?, saved_scope, note))
}
pub fn add_rule_replacing(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64) -> Result<i64, String> {
    add_rule_replacing_with_rationale(hive, text, quote, scope, replaces, RuleRationale::default())
}
pub fn add_rule_replacing_with_rationale(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64, meta: RuleRationale<'_>) -> Result<i64, String> {
    let text = text.trim();
    let prov = hive_protocol::rules::normalize_provenance(meta.source_kind, meta.source_url, quote, meta.source_quote, !meta.enforce_provenance)?;
    let quote = prov.source_quote.as_str();
    if text.is_empty() { return Err("give the rule and the owner's exact words".into()); }
    let namespace = hive_protocol::rules::normalize_namespace(meta.namespace)?;
    let scope = validate_scope(hive, scope)?;
    if meta.enforce_provenance {
        verify_rule_provenance(hive, &prov, meta.origin_task_id, replaces)?;
    }
    let active_conflict = check_rule_reversal_conflict(hive, &scope, text, replaces, meta.synthesis_note)?;
    let mode = hive_protocol::rules::infer_enforcement_mode(text, "");
    let (mut v_kind, mut v_cfg) = hive_protocol::rules::verifiers::compile_verifier_for_rule(text)
        .map(|(k, c)| (k.to_string(), c.to_string()))
        .unwrap_or_default();
    let eff_rat = {
        let (r, syn) = (meta.rationale.trim(), meta.synthesis_note.trim());
        match (r.is_empty(), syn.is_empty()) {
            (true, true) => String::new(),
            (false, true) => r.into(),
            (true, false) => format!("Synthesis: {syn}"),
            (false, false) => format!("{r} | Synthesis: {syn}"),
        }
    };
    let (fm, tr) = (meta.failure_mode.trim(), meta.tradeoff.trim());
    if replaces == 0 {
        for row in hive.db.all("select id, text from rules where active=1 and lower(scope)=lower(?) order by id", args!(scope)) {
            if is_duplicate_rule(&s(&row["text"]), text) {
                let id = row["id"].as_i64().unwrap_or(0);
                let allow_dg = i64::from(meta.allow_downgrade);
                hive.db.run(
                    "update rules set text=?, quote=?, enforcement_mode=?, verifier_kind=case when ?!='' or ?=1 then ? else verifier_kind end, verifier_config=case when ?!='' or ?=1 then ? else verifier_config end, rationale=case when ?!='' then ? else rationale end, failure_mode=case when ?!='' then ? else failure_mode end, tradeoff=case when ?!='' then ? else tradeoff end, origin_task_id=case when coalesce(origin_task_id,0)=0 and ?>0 then ? else origin_task_id end, namespace=case when ?!='' then ? else namespace end, source_kind=case when ?!='' then ? else source_kind end, source_url=case when ?!='' then ? else source_url end, source_quote=?, at=? where id=?",
                    args!(text, quote, mode, v_kind, allow_dg, v_kind, v_kind, allow_dg, v_cfg, eff_rat, eff_rat, fm, fm, tr, tr, meta.origin_task_id, meta.origin_task_id, namespace, namespace, prov.source_kind, prov.source_kind, prov.source_url, prov.source_url, prov.source_quote, now(), id),
                );
                if let Some(rr) = hive.db.get("select * from rules where id=?", args!(id)) {
                    crate::db::embeddings::index_rule_row(&hive.db, &rr);
                }
                hive.bump(); return Ok(id);
            }
        }
    }
    let supersede_target = if replaces > 0 && hive.db.get("select 1 from rules where id=?", args!(replaces)).is_some() {
        Some(replaces)
    } else if !meta.synthesis_note.trim().is_empty() {
        active_conflict
    } else {
        None
    };
    let (mut inherited_check_cmd, mut inherited_when_json) = (String::new(), String::new());
    if !meta.allow_downgrade {
        if let Some(old_id) = supersede_target {
            if let Some(old_row) = hive.db.get(
                "select coalesce(check_cmd,'') as check_cmd, coalesce(verifier_kind,'') as verifier_kind, coalesce(verifier_config,'') as verifier_config, coalesce(when_json,'') as when_json from rules where id=? and active=1",
                args!(old_id),
            ) {
                let (old_cmd, old_vk, old_vc, old_wj) = (
                    s(&old_row["check_cmd"]),
                    s(&old_row["verifier_kind"]),
                    s(&old_row["verifier_config"]),
                    s(&old_row["when_json"]),
                );
                if !old_cmd.trim().is_empty() || !old_vk.trim().is_empty() {
                    if !old_cmd.trim().is_empty() { inherited_check_cmd = old_cmd; }
                    if v_kind.trim().is_empty() && !old_vk.trim().is_empty() {
                        v_kind = old_vk;
                        v_cfg = old_vc;
                    }
                    if !old_wj.trim().is_empty() { inherited_when_json = old_wj; }
                }
            }
        }
    }
    let ts = now();
    let rid = hive.db.run(
        "insert into rules(text, quote, scope, check_cmd, when_json, enforcement_mode, verifier_kind, verifier_config, rationale, origin_task_id, failure_mode, tradeoff, namespace, source_kind, source_url, source_quote, at) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        args!(text, quote, scope, inherited_check_cmd, inherited_when_json, mode, v_kind, v_cfg, eff_rat, meta.origin_task_id, fm, tr, namespace, prov.source_kind, prov.source_url, prov.source_quote, ts),
    );
    if rid <= 0 { return Err("Hive could not save this rule.".into()); }
    if let Some(old_id) = supersede_target.filter(|&n| n > 0 && n != rid) {
        hive.db.run("update rules set active=0, status='archived', archived_at=?, superseded_by=? where id=?", args!(ts, rid, old_id));
        if let Some(old_row) = hive.db.get("select * from rules where id=?", args!(old_id)) {
            crate::db::embeddings::index_rule_row(&hive.db, &old_row);
        }
        crate::db::manager::prune_stale_decisions(hive);
    }
    if let Some(new_row) = hive.db.get("select * from rules where id=?", args!(rid)) {
        crate::db::embeddings::index_rule_row(&hive.db, &new_row);
    }
    hive.log(0, 0, 0, "hive", &format!("New rule R{rid} [{scope}]: {text}"));
    crate::db::manager::emit_event(hive, "rule_added", &scope, rid, text);
    hive.bump(); Ok(rid)
}

pub fn update_rule(hive: &Hive, actor: Actor, id: i64, text: Option<&str>, scope: Option<&str>) -> Result<Value, String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can edit rules.".into()); }
    let ex = hive.db.get("select * from rules where id=? and active=1", args!(id)).ok_or_else(|| format!("no active rule R{id}"))?;
    let next_text = text.map(str::trim).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| s(&ex["text"]));
    let next_scope = match scope { Some(sc) => validate_scope(hive, sc)?, None => s(&ex["scope"]) };
    hive.db.run("update rules set text=?, scope=?, at=? where id=?", args!(next_text, next_scope, now(), id));
    let updated = hive.db.get("select * from rules where id=?", args!(id)).unwrap_or(ex);
    crate::db::embeddings::index_rule_row(&hive.db, &updated);
    hive.bump();
    Ok(updated)
}

pub fn set_rule_meta(hive: &Hive, id: i64, check_cmd: &str, when: &Value) {
    if id <= 0 { return; }
    let cmd = check_cmd.trim();
    let wj = match when {
        Value::String(s) => s.trim().to_string(),
        other if other.is_object() && !other.as_object().unwrap().is_empty() => other.to_string(),
        _ => String::new(),
    };
    if !cmd.is_empty() || !wj.is_empty() {
        hive.db.run("update rules set check_cmd=case when ?!='' then ? else check_cmd end, when_json=case when ?!='' then ? else when_json end where id=?", args!(cmd, cmd, wj, wj, id));
        hive.bump();
    }
}

fn bump_rule_counters(hive: &Hive, ids: &[i64], sql: &str, extra: &[Value]) {
    let mut changed = false;
    for &id in ids.iter().filter(|&&i| i > 0) {
        let mut a = extra.to_vec(); a.push(json!(id));
        hive.db.run(sql, &a); changed = true;
    }
    if changed { hive.bump(); }
}
pub fn record_rule_exposures(hive: &Hive, ids: &[i64]) { bump_rule_counters(hive, ids, "update rules set exposures=coalesce(exposures,0)+1, last_hit=? where id=?", args!(now())); }
pub fn record_rule_acks(hive: &Hive, ids: &[i64], passed: bool) { let ts = now(); bump_rule_counters(hive, ids, "update rules set acks=coalesce(acks,0)+?, hits=coalesce(hits,0)+1, fails=coalesce(fails,0)+?, last_ack=?, last_hit=? where id=?", args!(i64::from(passed), i64::from(!passed), ts, ts)); }
pub fn record_rule_telemetry(hive: &Hive, ids: &[i64], passed: bool) { bump_rule_counters(hive, ids, "update rules set hits=coalesce(hits,0)+1, exposures=coalesce(exposures,0)+1, fails=coalesce(fails,0)+?, last_hit=? where id=?", args!(i64::from(!passed), now())); }

#[allow(clippy::too_many_arguments)]
pub fn record_telemetry_event(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, kind: &str, rule_ids: &[i64], memory_ids: &[i64], note: &str) {
    if rule_ids.is_empty() && memory_ids.is_empty() && task_id <= 0 { return; }
    let k = match kind.trim() { "exposure" | "" => "shown", other => other };
    hive.log(agent_id, task_id, 0, "context", &json!({"trigger": trigger, "kind": k, "rule_ids": rule_ids, "memory_ids": memory_ids, "note": short(note.trim(), 400)}).to_string());
}

pub fn record_context_inject(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, rule_ids: &[i64], note: &str) {
    record_telemetry_event(hive, task_id, agent_id, trigger, "shown", rule_ids, &[], note);
}

pub fn telemetry_usage(hive: &Hive, kind: &str, id: i64) -> Value {
    let want_mem = kind.trim().eq_ignore_ascii_case("memory");
    let field = if want_mem { "memory_ids" } else { "rule_ids" };
    let mut events = Vec::new();
    if id > 0 {
        let tbl = if want_mem { "memory" } else { "rules" };
        let (mut ids, mut frontier) = (vec![id], vec![id]);
        while !frontier.is_empty() && ids.len() < 16 {
            let mut next = Vec::new();
            for cur in frontier {
                for r in hive.db.all(&format!("select id from {tbl} where superseded_by=?"), args!(cur)) {
                    let prev = r["id"].as_i64().unwrap_or(0);
                    if prev > 0 && !ids.contains(&prev) { ids.push(prev); next.push(prev); }
                }
            }
            frontier = next;
        }
        let lc = ids.iter().map(|i| format!("instr(l.text,'{i}')>0")).collect::<Vec<_>>().join(" or ");
        let mut dedup: std::collections::HashSet<(i64, String, String, String)> = std::collections::HashSet::new();
        for r in hive.db.all(&format!("select l.id as log_id, l.at, l.task_id, l.text, coalesce(t.title,'') as title, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.who in ('context','influence') and ({lc}) order by l.id desc limit 200"), &[]) {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let inf = v["influences"].as_array().or_else(|| v["items"].as_array()).and_then(|arr| arr.iter().find(|x| x["id"].as_i64().is_some_and(|n| ids.contains(&n)) && x["kind"].as_str().unwrap_or("rule").eq_ignore_ascii_case(if want_mem { "memory" } else { "rule" })));
            if inf.is_none() && !v[field].as_array().is_some_and(|arr| arr.iter().any(|x| x.as_i64().is_some_and(|n| ids.contains(&n)))) { continue; }
            let (trig, raw_k, tid) = (s(&v["trigger"]), s(&v["kind"]), r["task_id"].as_i64().unwrap_or(0));
            let ek = match raw_k.as_str() { "influenced" | "influence" => "ack", "exposure" | "" => if inf.is_some() { "ack" } else if trig.starts_with("check") { "check" } else { "shown" }, other => other };
            let (da, ch) = (inf.map(|x| s(&x["default_action"])).unwrap_or_default(), inf.map(|x| s(&x["changed_to"])).unwrap_or_default());
            if !dedup.insert((tid, ek.into(), da.to_ascii_lowercase(), ch.to_ascii_lowercase())) { continue; }
            events.push(json!({"log_id": r["log_id"].as_i64().unwrap_or(0), "at": r["at"], "task_id": tid, "session_title": s(&r["title"]), "project": s(&r["project"]), "trigger": trig, "kind": ek, "note": s(&v["note"]), "default_action": da, "changed_to": ch}));
            if events.len() >= 30 { break; }
        }
        if !want_mem && events.len() < 30 {
            let mut seen: std::collections::HashSet<(i64, String)> = events.iter().map(|e| (e["task_id"].as_i64().unwrap_or(0), s(&e["kind"]))).collect();
            let hc = ids.iter().map(|i| format!("instr(l.text,'[R{i}]')>0 or instr(l.text,'- R{i} ')>0")).collect::<Vec<_>>().join(" or ");
            for r in hive.db.all(&format!("select l.id as log_id, l.at, l.task_id, l.who, l.text, coalesce(t.title,'') as title, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.id > (select coalesce(max(id),0) - 10000 from log) and l.who in ('session input','orchestrator input','model','agent','hive') and ({hc}) order by l.id desc limit 120"), &[]) {
                let (txt, tid, who) = (s(&r["text"]), r["task_id"].as_i64().unwrap_or(0), s(&r["who"]));
                let is_ack = ids.iter().any(|i| txt.contains(&format!("[R{i}]")));
                let is_shown = ids.iter().any(|i| txt.contains(&format!("- R{i} ")));
                if !is_ack && !is_shown { continue; }
                let ek = if is_ack && who != "session input" && who != "orchestrator input" { "ack" } else { "shown" };
                if !seen.insert((tid, ek.into())) { continue; }
                events.push(json!({"log_id": r["log_id"].as_i64().unwrap_or(0), "at": r["at"], "task_id": tid, "session_title": s(&r["title"]), "project": s(&r["project"]), "trigger": if ek == "ack" { "citation" } else { who.as_str() }, "kind": ek, "note": if ek == "ack" { short(&txt, 220) } else { String::new() }, "default_action": "", "changed_to": ""}));
                if events.len() >= 30 { break; }
            }
        }
    }
    json!({"kind": if want_mem { "memory" } else { "rule" }, "id": id, "events": events})
}
