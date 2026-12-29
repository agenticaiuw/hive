//! Compounding bug-class immune memory store: hierarchical meta-class clustering,
//! executable guard synthesis, counterfactual shadow->blocking promotion, precision EMA
//! circuit-breaker demotion, prose-rule sunsetting, and cross-agent bundle/telemetry queries.

use super::{canonical_folder, folder_matches, now, project_paths};
use crate::{hive::Hive, ops};
use hive_protocol::rules::immune::{
    evaluate_immune_guards_on_diff, format_immune_session_brief, validate_immune_pattern,
    verify_guard_counterfactual,
};
use hive_protocol::{infer_project, short, str_val as s};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const CIRCUIT_BREAKER_MIN_PRECISION: f64 = 0.75;
const CIRCUIT_BREAKER_MAX_FP: i64 = 3;
const PROMOTE_MIN_PRECISION: f64 = 0.85;
const EMA_ALPHA: f64 = 0.20;

fn scope_matches_target(scope: &str, proj: &str, folder: &str) -> bool {
    let sc = scope.trim();
    if sc.is_empty() || sc.eq_ignore_ascii_case("global") {
        return true;
    }
    let pl = proj.trim().to_ascii_lowercase();
    let fc = canonical_folder(folder);
    if let Some(p) = sc.strip_prefix("project:") {
        return !pl.is_empty() && p.trim().eq_ignore_ascii_case(&pl);
    }
    if let Some(f) = sc.strip_prefix("folder:") {
        return (!fc.is_empty() && folder_matches(&fc, f))
            || (!pl.is_empty() && infer_project(f).eq_ignore_ascii_case(&pl));
    }
    false
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 { break; }
    }
    out.trim_matches('-').to_string()
}

fn infer_guard_path_glob(data: &Value) -> String {
    let up = s(&data["upstream_source"]).trim().replace('\\', "/");
    if !up.is_empty() && up.contains('.') && !up.contains(' ') {
        if let Some((_, ext)) = up.rsplit_once('.') {
            if ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                return format!("**/*.{ext}");
            }
        }
    }
    let layers: Vec<String> = data["stack_layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|x| x.trim().to_ascii_lowercase())
        .collect();
    if layers.iter().any(|l| l.contains("swift") || l.contains("macos") || l.contains("ios")) {
        return "**/*.swift".into();
    }
    if layers.iter().any(|l| l.contains("rust") || l.contains("cargo")) {
        return "**/*.rs".into();
    }
    if layers.iter().any(|l| l.contains("python") || l.contains("pytest")) {
        return "**/*.py".into();
    }
    if layers.iter().any(|l| l.contains("golang") || l == "go") {
        return "**/*.go".into();
    }
    if layers.iter().any(|l| l.contains("kotlin") || l.contains("android")) {
        return "**/*.{kt,kts}".into();
    }
    if layers.iter().any(|l| l.contains("svelte") || l.contains("react") || l.contains("typescript") || l.contains("javascript") || l.contains("frontend") || l.contains("web")) {
        return "**/*.{ts,tsx,js,jsx,svelte,vue,html,css}".into();
    }
    String::new()
}

fn is_shell_cmd_pattern(pat: &str, scope: &str) -> bool {
    let low = pat.to_ascii_lowercase();
    scope.starts_with("cmd:")
        || [
            "git push", "git\\s+push", "git\\s+reset", "git\\s+checkout",
            "rm\\s+-rf", "curl\\s+-", "wget\\s+", "sudo\\s+", "chmod\\s+", "docker\\s+",
        ]
        .iter()
        .any(|k| low.contains(k))
}

fn bug_class_tokens(title: &str, data: &Value) -> HashSet<String> {
    let layers = data["stack_layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let txt = format!(
        "{title} {} {} {} {layers}",
        s(&data["invariant"]),
        s(&data["category"]),
        s(&data["upstream_source"])
    );
    hive_protocol::rules::content_words(&txt).into_iter().collect()
}

fn token_overlap_score(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    let denom = a.len().min(b.len());
    if denom == 0 { return 0.0; }
    let shared = a
        .iter()
        .filter(|ta| b.iter().any(|tb| hive_protocol::rules::word_stem_eq(ta, tb)))
        .count();
    shared as f64 / denom as f64
}

fn shared_token_count(a: &HashSet<String>, b: &HashSet<String>) -> usize {
    a.iter()
        .filter(|ta| b.iter().any(|tb| hive_protocol::rules::word_stem_eq(ta, tb)))
        .count()
}

fn maybe_seed_project_lineage(hive: &Hive, scope: &str, title: &str, data: &Value) -> bool {
    let up = s(&data["upstream_source"]).trim().to_string();
    let sibs: Vec<String> = data["sibling_sweep"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
    if up.is_empty() || sibs.is_empty() { return false; }
    let exists = hive.db.all(
        "select data_json from objects where kind='project_lineage' and status not in ('deleted','archived') and lower(scope)=lower(?) limit 50",
        args!(scope),
    ).into_iter().any(|r| {
        serde_json::from_str::<Value>(&s(&r["data_json"]))
            .ok()
            .is_some_and(|d| s(&d["upstream_generator"]).trim().eq_ignore_ascii_case(&up))
    });
    if exists { return false; }
    let surface = sibs.first().cloned().unwrap_or_else(|| short(title, 80));
    let pay = json!({
        "kind": "project_lineage",
        "scope": scope,
        "status": "open",
        "title": short(&format!("Lineage: {surface} <- {up}"), 120),
        "source": "immune.auto_lineage",
        "data": {
            "surface": surface,
            "upstream_generator": up,
            "sibling_surfaces": sibs,
            "audit_cmd": s(&data["population_audit_cmd"]),
        }
    });
    ops::put_object(hive, &pay).is_ok()
}

/// Synchronizes a `bug_class` object into `bug_class_links`, `immune_guards`, optional
/// `project_lineage`, and matching `immune_meta_classes`.
pub fn sync_bug_class_into_immune(
    hive: &Hive,
    bc_id: i64,
    title: &str,
    data: &Value,
    scope: &str,
    check_cmd: &str,
    _origin_tid: i64,
) -> Value {
    if bc_id <= 0 { return json!({"ok": false}); }
    let ts = now();
    let origin_proj = s(&data["origin_project"]).trim().to_string();
    let cat = s(&data["category"]).trim().to_string();
    let inv = s(&data["invariant"]).trim().to_string();
    let guard_txt = s(&data["prevention_guard"]).trim().to_string();

    // 1. Upsert `bug_class_links` without clobbering existing promotion stage or telemetry counters.
    let existing_link = hive.db.get("select bug_class_id, meta_class_id, promotion_stage from bug_class_links where bug_class_id=?", args!(bc_id));
    let mut meta_id = existing_link.as_ref().and_then(|r| r["meta_class_id"].as_i64()).unwrap_or(0);
    if existing_link.is_none() {
        hive.db.run(
            "insert or ignore into bug_class_links(bug_class_id, meta_class_id, origin_project, promotion_stage, updated) values(?, 0, ?, 'prose', ?)",
            args!(bc_id, origin_proj, ts),
        );
    } else {
        hive.db.run(
            "update bug_class_links set origin_project=case when trim(origin_project)='' then ? else origin_project end, updated=? where bug_class_id=?",
            args!(origin_proj, ts, bc_id),
        );
    }

    // 2. Auto-seed `project_lineage` when upstream_source + sibling_sweep are present.
    let lineage_seeded = maybe_seed_project_lineage(hive, scope, title, data);

    // 3. Synthesize or update shadow `immune_guards` candidate from valid detection_pattern or check_cmd.
    let raw_pat = s(&data["detection_pattern"]).trim().to_string();
    let mut guard_id = 0i64;
    let candidate: Option<(String, &str)> = if let Some((norm_pat, eng)) = validate_immune_pattern(&raw_pat) {
        let eff_eng = if eng == "regex" && is_shell_cmd_pattern(&norm_pat, scope) { "cmd_guard" } else { eng };
        Some((norm_pat, eff_eng))
    } else if !check_cmd.trim().is_empty() {
        Some((short(check_cmd.trim(), 240), "check_cmd"))
    } else {
        None
    };

    if let Some((pattern, engine)) = candidate {
        let fix_hint = short(if !guard_txt.is_empty() { &guard_txt } else { &inv }, 240);
        let path_glob = infer_guard_path_glob(data);
        let tool_glob = if engine == "cmd_guard" { "Bash|run_command|mac_shell|windows_shell|shell" } else { "" };
        if let Some(ex) = hive.db.get("select id, stage from immune_guards where bug_class_id=? and engine=? order by id asc limit 1", args!(bc_id, engine)) {
            guard_id = ex["id"].as_i64().unwrap_or(0);
            hive.db.run(
                "update immune_guards set pattern=?, scope=?, path_glob=case when trim(path_glob)='' then ? else path_glob end, fix_hint=?, updated=? where id=?",
                args!(pattern, scope, path_glob, fix_hint, ts, guard_id),
            );
        } else {
            guard_id = hive.db.run(
                "insert into immune_guards(bug_class_id, meta_class_id, engine, scope, path_glob, tool_glob, pattern, fix_hint, severity, stage, enabled, created, updated) values(?, ?, ?, ?, ?, ?, ?, ?, 'warn', 'shadow', 1, ?, ?)",
                args!(bc_id, meta_id, engine, scope, path_glob, tool_glob, pattern, fix_hint, ts, ts),
            );
            hive.db.run(
                "update bug_class_links set promotion_stage=case when promotion_stage='prose' then 'shadow_guard' else promotion_stage end, updated=? where bug_class_id=?",
                args!(ts, bc_id),
            );
        }
    }

    // @synthesis: preserve all 2fdc361d token-overlap and category clustering criteria while strictly extending meta-class attachment, clustering, and context ranking with selective Int8 semantic similarity so zero-keyword-overlap paraphrases cluster cleanly.
    // 4. Attach to existing meta-class if strong token + category OR semantic vector match exists.
    if meta_id == 0 {
        let bc_toks = bug_class_tokens(title, data);
        let bc_text = format!("{title}. {inv} {cat}");
        let sem_thresh = if crate::db::embeddings::active_embedder_info(&hive.db).1 == crate::db::embeddings::MINILM_MODEL_ID {
            0.32f32
        } else {
            0.42f32
        };
        if !bc_toks.is_empty() {
            let best = hive.db.all("select id, title, category, root_invariant from immune_meta_classes order by member_count desc, id asc limit 60", &[]).into_iter().filter_map(|m| {
                let mid = m["id"].as_i64().unwrap_or(0);
                let mcat = s(&m["category"]);
                let mtext = format!("{} {} {}", s(&m["title"]), s(&m["root_invariant"]), mcat);
                let mtoks: HashSet<String> = hive_protocol::rules::content_words(&mtext).into_iter().collect();
                let ov = token_overlap_score(&bc_toks, &mtoks);
                let sc = shared_token_count(&bc_toks, &mtoks);
                let same_cat = !cat.is_empty() && mcat.eq_ignore_ascii_case(&cat);
                let sem = crate::db::embeddings::text_similarity(&hive.db, &bc_text, &mtext);
                let score = ov.max(sem as f64) + if same_cat { 0.15 } else { 0.0 };
                (mid > 0 && ((same_cat && sc >= 2) || ov >= 0.45 || sem >= sem_thresh)).then_some(((score * 1000.0) as i64, mid))
            }).max_by_key(|x| x.0);
            if let Some((_, mid)) = best {
                meta_id = mid;
                hive.db.run("update bug_class_links set meta_class_id=?, updated=? where bug_class_id=?", args!(meta_id, ts, bc_id));
                if guard_id > 0 {
                    hive.db.run("update immune_guards set meta_class_id=?, updated=? where id=?", args!(meta_id, ts, guard_id));
                }
                refresh_meta_class_counts(hive, meta_id);
            }
        }
    }

    json!({"ok": true, "bug_class_id": bc_id, "meta_class_id": meta_id, "guard_id": guard_id, "lineage_seeded": lineage_seeded})
}

fn refresh_meta_class_counts(hive: &Hive, meta_id: i64) {
    if meta_id <= 0 { return; }
    let members = hive.db.get("select count(*) as n from bug_class_links where meta_class_id=?", args!(meta_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let recs = hive.db.get("select coalesce(sum(recurrences),0) as n from bug_class_links where meta_class_id=?", args!(meta_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    hive.db.run("update immune_meta_classes set member_count=?, recurrence_count=?, updated=? where id=?", args!(members, recs, now(), meta_id));
}

fn record_single_immune_event(hive: &Hive, ev: &Value) -> Result<Value, String> {
    let raw_kind = s(&ev["event_kind"]).trim().to_ascii_lowercase();
    let kind = match raw_kind.as_str() {
        "injected" | "caught" | "blocked" | "prevented" | "false_positive" | "overridden" | "recurred" => raw_kind,
        "hit" => "caught".into(),
        "fp" => "false_positive".into(),
        other => return Err(format!("Unsupported immune event_kind `{other}`.")),
    };
    let ts = now();
    let guard_id = ev["guard_id"].as_i64().unwrap_or(0);
    let mut bc_id = ev["bug_class_id"].as_i64().unwrap_or(0);
    let mut meta_id = ev["meta_class_id"].as_i64().unwrap_or(0);
    if guard_id > 0 && (bc_id == 0 || meta_id == 0) {
        if let Some(g) = hive.db.get("select bug_class_id, meta_class_id from immune_guards where id=?", args!(guard_id)) {
            if bc_id == 0 { bc_id = g["bug_class_id"].as_i64().unwrap_or(0); }
            if meta_id == 0 { meta_id = g["meta_class_id"].as_i64().unwrap_or(0); }
        }
    }
    if bc_id > 0 && meta_id == 0 {
        meta_id = hive.db.get("select meta_class_id from bug_class_links where bug_class_id=?", args!(bc_id)).and_then(|r| r["meta_class_id"].as_i64()).unwrap_or(0);
    }
    let harness = short(s(&ev["harness"]).trim(), 32);
    let session_key = short(s(&ev["session_key"]).trim(), 120);
    let task_id = ev["task_id"].as_i64().unwrap_or(0);
    let detail = short(s(&ev["detail"]).trim(), 280);

    let event_id = hive.db.run(
        "insert into immune_events(at, bug_class_id, meta_class_id, guard_id, harness, session_key, task_id, event_kind, detail) values(?,?,?,?,?,?,?,?,?)",
        args!(ts, bc_id, meta_id, guard_id, harness, session_key, task_id, kind, detail),
    );

    let mut demoted = false;
    let is_true_hit = matches!(kind.as_str(), "caught" | "blocked" | "prevented");
    let is_fp = matches!(kind.as_str(), "false_positive" | "overridden");

    if guard_id > 0 && (is_true_hit || is_fp) {
        if let Some(g) = hive.db.get("select catch_count, fp_count, precision_ema, stage from immune_guards where id=?", args!(guard_id)) {
            let mut catches = g["catch_count"].as_i64().unwrap_or(0);
            let mut fps = g["fp_count"].as_i64().unwrap_or(0);
            let prev_ema = g["precision_ema"].as_f64().unwrap_or(1.0);
            let stage = s(&g["stage"]);
            let obs = if is_true_hit { catches += 1; 1.0 } else { fps += 1; 0.0 };
            let next_ema = if catches + fps == 1 {
                if is_true_hit { 1.0 } else { 0.5 }
            } else {
                ((1.0 - EMA_ALPHA) * prev_ema + EMA_ALPHA * obs).clamp(0.0, 1.0)
            };
            let should_demote = stage == "blocking"
                && (fps >= CIRCUIT_BREAKER_MAX_FP || (catches + fps >= 2 && next_ema < CIRCUIT_BREAKER_MIN_PRECISION));
            if should_demote {
                demoted = true;
                hive.db.run(
                    "update immune_guards set catch_count=?, fp_count=?, precision_ema=?, stage='shadow', severity='warn', updated=? where id=?",
                    args!(catches, fps, next_ema, ts, guard_id),
                );
                if bc_id > 0 {
                    hive.db.run("update bug_class_links set promotion_stage='shadow_guard', precision_ema=?, updated=? where bug_class_id=?", args!(next_ema, ts, bc_id));
                }
                let ev_obj = json!({"event_kind":"immune_guard_demoted","guard_id":guard_id,"bug_class_id":bc_id,"fp_count":fps,"precision_ema":next_ema,"at":ts});
                hive.db.run(
                    "insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event','','open',?,?,?,?)",
                    args!(format!("immune_guard_demoted: guard #{guard_id}"), ev_obj.to_string(), ts, ts),
                );
            } else {
                hive.db.run(
                    "update immune_guards set catch_count=?, fp_count=?, precision_ema=?, updated=? where id=?",
                    args!(catches, fps, next_ema, ts, guard_id),
                );
            }
        }
    }

    if bc_id > 0 {
        hive.db.run("insert or ignore into bug_class_links(bug_class_id, meta_class_id, updated) values(?, ?, ?)", args!(bc_id, meta_id, ts));
        match kind.as_str() {
            "injected" => { hive.db.run("update bug_class_links set exposures=exposures+1, last_triggered_at=?, updated=? where bug_class_id=?", args!(ts, ts, bc_id)); }
            "caught" | "blocked" | "prevented" => {
                hive.db.run("update bug_class_links set catches=catches+1, precision_ema=min(1.0, (1.0-?)*precision_ema + ?), last_triggered_at=?, updated=? where bug_class_id=?", args!(EMA_ALPHA, EMA_ALPHA, ts, ts, bc_id));
            }
            "false_positive" | "overridden" => {
                hive.db.run("update bug_class_links set false_positives=false_positives+1, precision_ema=max(0.0, (1.0-?)*precision_ema), last_triggered_at=?, updated=? where bug_class_id=?", args!(EMA_ALPHA, ts, ts, bc_id));
            }
            "recurred" => {
                hive.db.run("update bug_class_links set recurrences=recurrences+1, last_triggered_at=?, updated=? where bug_class_id=?", args!(ts, ts, bc_id));
                if meta_id > 0 { refresh_meta_class_counts(hive, meta_id); }
            }
            _ => {}
        }
    }

    Ok(json!({"ok": true, "id": event_id, "event_kind": kind, "guard_id": guard_id, "bug_class_id": bc_id, "meta_class_id": meta_id, "demoted": demoted}))
}

/// Records one or a batch of immune events (`POST /api/immune/events` or internal hooks).
pub fn record_immune_event(hive: &Hive, body: &Value) -> Result<Value, String> {
    if let Some(arr) = body["events"].as_array() {
        let mut recorded = Vec::with_capacity(arr.len());
        let mut demoted = 0usize;
        for item in arr {
            let r = record_single_immune_event(hive, item)?;
            if r["demoted"] == true { demoted += 1; }
            recorded.push(r);
        }
        return Ok(json!({"ok": true, "count": recorded.len(), "demoted": demoted, "events": recorded}));
    }
    record_single_immune_event(hive, body)
}

/// Consolidation Manager immune memory pass:
/// 1. Backfills `bug_class_links` + shadow `immune_guards` across the full `bug_class` corpus.
/// 2. Clusters overlapping `bug_class` rows (`>= 2` members) into `immune_meta_classes`.
/// 3. Runs counterfactual clean-repo verification and promotes high-precision guards `shadow -> blocking`.
/// 4. Enforces `precision_ema` / FP circuit-breaker demotion (`blocking -> shadow`).
/// 5. Sunsets redundant prose rules once backed by verified deterministic blocking guards.
pub fn consolidate_immune_memory(hive: &Hive) -> Value {
    let ts = now();
    let rows = hive.db.all(
        "select id, scope, title, coalesce(check_cmd,'') as check_cmd, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by id asc",
        &[],
    );

    let mut guards_synthesized = 0usize;
    struct BcInfo {
        id: i64,
        title: String,
        category: String,
        invariant: String,
        prevention_guard: String,
        tokens: HashSet<String>,
    }
    let mut infos = Vec::with_capacity(rows.len());
    for r in &rows {
        let (id, sc, title, cmd) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]), s(&r["title"]), s(&r["check_cmd"]));
        if id <= 0 { continue; }
        let data: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let had_guard = hive.db.get("select 1 from immune_guards where bug_class_id=? limit 1", args!(id)).is_some();
        let synced = sync_bug_class_into_immune(hive, id, &title, &data, &sc, &cmd, 0);
        if !had_guard && synced["guard_id"].as_i64().unwrap_or(0) > 0 {
            guards_synthesized += 1;
        }
        infos.push(BcInfo {
            id,
            title: title.clone(),
            category: s(&data["category"]).trim().to_ascii_lowercase(),
            invariant: s(&data["invariant"]).trim().to_string(),
            prevention_guard: s(&data["prevention_guard"]).trim().to_string(),
            tokens: bug_class_tokens(&title, &data),
        });
    }

    // Pass 2: Greedy connected-component clustering of overlapping or semantically paraphrased
    // bug_class rows into immune_meta_classes.
    let n = infos.len();
    let emb = hive.db.embeddings.embedder();
    let sem_cluster_thresh = if emb.model_id() == crate::db::embeddings::MINILM_MODEL_ID { 0.32f32 } else { 0.45f32 };
    let qvecs: Vec<hive_protocol::embeddings::QuantizedVec> = infos
        .iter()
        .map(|b| emb.embed_quantized(&format!("{}. {} {}", b.title, b.invariant, b.category)))
        .collect();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x { p[x] = p[p[x]]; x = p[x]; }
        x
    }
    for i in 0..n {
        for j in (i + 1)..n {
            let same_cat = !infos[i].category.is_empty() && infos[i].category == infos[j].category;
            let ov = token_overlap_score(&infos[i].tokens, &infos[j].tokens);
            let sc = shared_token_count(&infos[i].tokens, &infos[j].tokens);
            let sem = hive_protocol::embeddings::cosine_i8_unit(
                &qvecs[i].bytes,
                qvecs[i].scale,
                &qvecs[j].bytes,
                qvecs[j].scale,
            );
            if ov >= 0.40 || (same_cat && sc >= 2) || sem >= sem_cluster_thresh {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                if ri != rj { parent[rj] = ri; }
            }
        }
    }
    let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        clusters.entry(find(&mut parent, i)).or_default().push(i);
    }

    let mut meta_classes_upserted = 0usize;
    for members in clusters.values() {
        if members.len() < 2 { continue; }
        // Reuse existing meta_class if any member already belongs to one, else create from shared tokens/category.
        let existing_mid = members.iter().find_map(|&idx| {
            hive.db.get("select meta_class_id from bug_class_links where bug_class_id=? and meta_class_id>0", args!(infos[idx].id))
                .and_then(|r| r["meta_class_id"].as_i64())
                .filter(|&m| m > 0)
        });
        let primary = &infos[members[0]];
        let cat = members.iter().map(|&idx| infos[idx].category.as_str()).find(|c| !c.is_empty()).unwrap_or("code_pattern");
        // Find most common substantive tokens across cluster members for a clean descriptive meta-class title
        let mut freq: BTreeMap<String, usize> = BTreeMap::new();
        for &idx in members {
            for t in &infos[idx].tokens { *freq.entry(t.clone()).or_insert(0) += 1; }
        }
        let mut top_toks: Vec<(String, usize)> = freq.into_iter().filter(|(_, c)| *c >= 2).collect();
        top_toks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let key_terms: Vec<String> = top_toks.into_iter().take(3).map(|(w, _)| w).collect();
        let meta_title = if !key_terms.is_empty() {
            short(&format!("{} ({})", key_terms.join(" / "), cat.replace('_', " ")), 100)
        } else {
            short(&primary.title, 100)
        };
        let slug = {
            let base = slugify(&format!("{cat}-{}", if !key_terms.is_empty() { key_terms.join("-") } else { primary.title.clone() }));
            if base.is_empty() { format!("meta-{}", primary.id) } else { base }
        };
        let root_inv = members
            .iter()
            .map(|&idx| infos[idx].invariant.as_str())
            .filter(|s| !s.is_empty())
            .max_by_key(|s| s.len())
            .map(|s| short(s, 280))
            .unwrap_or_default();
        let playbook = members
            .iter()
            .map(|&idx| infos[idx].prevention_guard.as_str())
            .filter(|s| !s.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(" | ");

        let meta_id = if let Some(mid) = existing_mid {
            hive.db.run(
                "update immune_meta_classes set root_invariant=case when length(?)>length(root_invariant) then ? else root_invariant end, prevention_playbook=case when trim(?)!='' then ? else prevention_playbook end, updated=? where id=?",
                args!(root_inv, root_inv, short(&playbook, 320), short(&playbook, 320), ts, mid),
            );
            mid
        } else if let Some(by_slug) = hive.db.get("select id from immune_meta_classes where slug=?", args!(slug)) {
            by_slug["id"].as_i64().unwrap_or(0)
        } else {
            meta_classes_upserted += 1;
            hive.db.run(
                "insert into immune_meta_classes(slug, title, category, root_invariant, prevention_playbook, member_count, created, updated) values(?,?,?,?,?,?,?,?)",
                args!(slug, meta_title, cat, root_inv, short(&playbook, 320), members.len() as i64, ts, ts),
            )
        };
        if meta_id > 0 {
            crate::db::embeddings::index_immune_meta_class(&hive.db, meta_id, &meta_title, cat, &root_inv, &playbook);
            for &idx in members {
                let bid = infos[idx].id;
                hive.db.run("update bug_class_links set meta_class_id=?, updated=? where bug_class_id=?", args!(meta_id, ts, bid));
                hive.db.run("update immune_guards set meta_class_id=?, updated=? where bug_class_id=?", args!(meta_id, ts, bid));
            }
            refresh_meta_class_counts(hive, meta_id);
        }
    }

    // Pass 3 & 4: Counterfactual clean-repo verification, shadow -> blocking promotion, and circuit-breaker demotion.
    let projs = project_paths(&hive.db);
    let mut guards_promoted = 0usize;
    let mut guards_demoted = 0usize;
    let guard_rows = hive.db.all(
        "select id, bug_class_id, engine, scope, path_glob, pattern, stage, fp_count, catch_count, verified_clean_repos, precision_ema from immune_guards where enabled=1 order by id asc",
        &[],
    );
    for g in &guard_rows {
        let gid = g["id"].as_i64().unwrap_or(0);
        let bc_id = g["bug_class_id"].as_i64().unwrap_or(0);
        let (eng, sc, pg, pat, stage) = (s(&g["engine"]), s(&g["scope"]), s(&g["path_glob"]), s(&g["pattern"]), s(&g["stage"]));
        let (fps, catches, mut verified_repos, ema) = (
            g["fp_count"].as_i64().unwrap_or(0),
            g["catch_count"].as_i64().unwrap_or(0),
            g["verified_clean_repos"].as_i64().unwrap_or(0),
            g["precision_ema"].as_f64().unwrap_or(1.0),
        );
        if stage == "blocking" && (fps >= CIRCUIT_BREAKER_MAX_FP || (catches + fps >= 2 && ema < CIRCUIT_BREAKER_MIN_PRECISION)) {
            hive.db.run("update immune_guards set stage='shadow', severity='warn', updated=? where id=?", args!(ts, gid));
            if bc_id > 0 {
                hive.db.run("update bug_class_links set promotion_stage='shadow_guard', updated=? where bug_class_id=?", args!(ts, bc_id));
            }
            guards_demoted += 1;
            continue;
        }
        if stage == "shadow" && fps == 0 && ema >= PROMOTE_MIN_PRECISION {
            if verified_repos == 0 && !matches!(eng.as_str(), "check_cmd" | "cmd_guard") {
                let dirs: Vec<PathBuf> = projs
                    .iter()
                    .filter(|(sl, p)| Path::new(p).is_dir() && scope_matches_target(&sc, sl, p))
                    .map(|(_, p)| PathBuf::from(p))
                    .take(4)
                    .collect();
                if !dirs.is_empty() {
                    let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
                    let rep = verify_guard_counterfactual(&eng, &pat, &pg, &refs, 120);
                    if rep.passed {
                        verified_repos = rep.repos_scanned as i64;
                        hive.db.run("update immune_guards set verified_clean_repos=?, updated=? where id=?", args!(verified_repos, ts, gid));
                    }
                }
            }
            let has_prev_guard = infos.iter().find(|b| b.id == bc_id).is_some_and(|b| !b.prevention_guard.is_empty());
            let ready = (verified_repos >= 1 && (catches >= 1 || has_prev_guard))
                || (catches >= 2 && fps == 0 && ema >= PROMOTE_MIN_PRECISION);
            if ready {
                hive.db.run("update immune_guards set stage='blocking', severity='block', updated=? where id=?", args!(ts, gid));
                if bc_id > 0 {
                    hive.db.run("update bug_class_links set promotion_stage='blocking_guard', updated=? where bug_class_id=?", args!(ts, bc_id));
                }
                guards_promoted += 1;
            }
        }
    }

    // Pass 5: Sunset redundant prose rules once backed by verified deterministic blocking guards.
    let mut prose_rules_sunset = 0usize;
    let mut bug_classes_retired_prose = 0usize;
    let blocking_bcs = hive.db.all(
        "select g.id as gid, g.bug_class_id as bid, g.scope as gscope, g.verified_clean_repos as vcr, g.catch_count as cc, coalesce(l.recurrences,0) as rec, coalesce(l.promotion_stage,'') as pstage from immune_guards g left join bug_class_links l on l.bug_class_id=g.bug_class_id where g.enabled=1 and g.stage='blocking' and g.fp_count=0 and (g.verified_clean_repos>=1 or g.catch_count>=3) and coalesce(l.recurrences,0)=0",
        &[],
    );
    for row in &blocking_bcs {
        let (gid, bid, gscope, pstage) = (
            row["gid"].as_i64().unwrap_or(0),
            row["bid"].as_i64().unwrap_or(0),
            s(&row["gscope"]),
            s(&row["pstage"]),
        );
        if bid <= 0 { continue; }
        if pstage != "retired" {
            hive.db.run("update bug_class_links set promotion_stage='retired', updated=? where bug_class_id=?", args!(ts, bid));
            bug_classes_retired_prose += 1;
        }
        let Some(bc) = infos.iter().find(|b| b.id == bid) else { continue };
        let bc_norm = format!("{} {}", bc.title, bc.invariant);
        let bc_toks: HashSet<String> = hive_protocol::rules::content_words(&bc_norm).into_iter().collect();
        if bc_toks.len() < 3 { continue; }
        for r in hive.db.all("select id, text, coalesce(quote,'') as quote, scope from rules where active=1 and (code is null or code='') and trim(coalesce(check_cmd,''))=''", &[]) {
            let (rid, rtxt, rquote, rsc) = (r["id"].as_i64().unwrap_or(0), s(&r["text"]), s(&r["quote"]), s(&r["scope"]));
            let same_scope = gscope.eq_ignore_ascii_case("global") || gscope.is_empty() || rsc.eq_ignore_ascii_case(&gscope) || (rsc.is_empty() && gscope.eq_ignore_ascii_case("global"));
            if !same_scope { continue; }
            let rtoks: HashSet<String> = hive_protocol::rules::content_words(&rtxt).into_iter().collect();
            let dup = ops::is_duplicate_rule(&rtxt, &bc.invariant)
                || (rquote.to_ascii_lowercase().contains("distilled bug-class") && token_overlap_score(&rtoks, &bc_toks) >= 0.65)
                || token_overlap_score(&rtoks, &bc_toks) >= 0.80;
            if dup {
                hive.db.run("update rules set active=0, archived_at=?, superseded_by=0 where id=?", args!(ts, rid));
                let ev_obj = json!({"event_kind":"immune_prose_sunset","rule_id":rid,"guard_id":gid,"bug_class_id":bid,"summary":format!("Backed by verified blocking immune guard #{gid}"),"at":ts});
                hive.db.run(
                    "insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'done',?,?,?,?)",
                    args!(rsc.trim(), short(&format!("immune_prose_sunset: R{rid} -> guard #{gid}"), 120), ev_obj.to_string(), ts, ts),
                );
                prose_rules_sunset += 1;
            }
        }
    }

    let meta_total = hive.db.get("select count(*) as n from immune_meta_classes", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    json!({
        "meta_classes_total": meta_total,
        "meta_classes_upserted": meta_classes_upserted,
        "guards_synthesized": guards_synthesized,
        "guards_promoted": guards_promoted,
        "guards_demoted": guards_demoted,
        "prose_rules_sunset": prose_rules_sunset,
        "bug_classes_retired_prose": bug_classes_retired_prose,
    })
}

/// Builds the compact cross-agent immune bundle for `GET /api/immune/bundle?folder=...&project=...`.
pub fn build_immune_bundle(hive: &Hive, folder: &str, project: &str) -> Value {
    let eff_proj = if !project.trim().is_empty() { project.trim().to_string() } else { infer_project(folder) };
    let mut guards = Vec::new();
    let mut active_meta_ids: HashSet<i64> = HashSet::new();
    for g in hive.db.all(
        "select g.id, g.bug_class_id, g.meta_class_id, g.engine, g.scope, g.path_glob, g.tool_glob, g.pattern, g.fix_hint, g.severity, g.stage, g.enabled, g.fp_count, g.catch_count, g.verified_clean_repos, g.precision_ema, coalesce(o.title,'') as bc_title, coalesce(json_extract(o.data_json,'$.invariant'),'') as invariant from immune_guards g left join objects o on o.id=g.bug_class_id where g.enabled=1 order by case g.stage when 'blocking' then 0 else 1 end, g.precision_ema desc, g.id asc limit 120",
        &[],
    ) {
        if !scope_matches_target(&s(&g["scope"]), &eff_proj, folder) { continue; }
        let mid = g["meta_class_id"].as_i64().unwrap_or(0);
        if mid > 0 { active_meta_ids.insert(mid); }
        guards.push(json!({
            "id": g["id"],
            "bug_class_id": g["bug_class_id"],
            "meta_class_id": mid,
            "title": if !s(&g["bc_title"]).trim().is_empty() { s(&g["bc_title"]) } else { format!("Guard #{}", g["id"]) },
            "invariant": short(&s(&g["invariant"]), 200),
            "engine": g["engine"],
            "scope": g["scope"],
            "path_glob": g["path_glob"],
            "tool_glob": g["tool_glob"],
            "pattern": g["pattern"],
            "fix_hint": g["fix_hint"],
            "severity": g["severity"],
            "stage": g["stage"],
            "enabled": g["enabled"],
            "fp_count": g["fp_count"],
            "catch_count": g["catch_count"],
            "verified_clean_repos": g["verified_clean_repos"],
            "precision_ema": g["precision_ema"],
        }));
    }

    let mut jit_alerts = Vec::new();
    for r in hive.db.all(
        "select o.id, o.scope, o.title, o.data_json, coalesce(l.meta_class_id,0) as meta_class_id, coalesce(l.promotion_stage,'prose') as promotion_stage from objects o left join bug_class_links l on l.bug_class_id=o.id where o.kind='bug_class' and o.status not in ('deleted','archived') order by o.updated desc, o.id desc limit 100",
        &[],
    ) {
        if !scope_matches_target(&s(&r["scope"]), &eff_proj, folder) { continue; }
        let mid = r["meta_class_id"].as_i64().unwrap_or(0);
        if mid > 0 { active_meta_ids.insert(mid); }
        let stage = s(&r["promotion_stage"]);
        if matches!(stage.as_str(), "blocking_guard" | "retired") { continue; }
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
        let inv = s(&d["invariant"]);
        if inv.trim().is_empty() { continue; }
        jit_alerts.push(json!({
            "id": r["id"],
            "meta_class_id": mid,
            "title": short(&s(&r["title"]), 90),
            "invariant": short(&inv, 200),
            "promotion_stage": stage,
            "path_glob": infer_guard_path_glob(&d),
            "upstream_source": short(&s(&d["upstream_source"]), 160),
            "sibling_sweep": d["sibling_sweep"],
            "prevention_guard": short(&s(&d["prevention_guard"]), 160),
        }));
    }

    let meta_classes: Vec<Value> = hive.db.all(
        "select id, slug, title, category, root_invariant, prevention_playbook, recurrence_count, member_count from immune_meta_classes order by member_count desc, recurrence_count desc, updated desc limit 30",
        &[],
    ).into_iter().filter(|m| {
        let mid = m["id"].as_i64().unwrap_or(0);
        active_meta_ids.is_empty() || active_meta_ids.contains(&mid) || hive.db.get("select 1 from bug_class_links l join objects o on o.id=l.bug_class_id where l.meta_class_id=? and (lower(o.scope)='global' or trim(o.scope)='' or lower(o.scope)=lower(?)) limit 1", args!(mid, format!("project:{eff_proj}"))).is_some()
    }).take(5).collect();

    let lineage = hive.matching_project_lineage(&eff_proj, folder, &[], 5);
    let version = hive.db.get("select max(u) as v from (select coalesce(max(updated),0) as u from immune_guards union all select coalesce(max(updated),0) from immune_meta_classes union all select coalesce(max(updated),0) from bug_class_links)", &[]).and_then(|r| r["v"].as_i64()).unwrap_or(0);

    json!({
        "version": version,
        "project": eff_proj,
        "meta_classes": meta_classes,
        "guards": guards,
        "jit_alerts": jit_alerts,
        "project_lineage": lineage,
        "stats": immune_health_summary(hive),
    })
}

/// Surfaces matching `immune_meta_classes` + active `immune_guards` for native `start_tasks`,
/// `spawn_subagent`, and `task_start`, recording `injected` telemetry events.
pub fn matching_immune_context(
    hive: &Hive,
    proj: &str,
    folder: &str,
    paths: &[String],
    ctx: &[String],
    harness: &str,
    task_id: i64,
    limit: usize,
) -> (Vec<Value>, Vec<Value>) {
    let bundle = build_immune_bundle(hive, folder, proj);
    let ctx_str = ctx.join(" ");
    let ctoks: HashSet<String> = hive_protocol::rules::content_words(&ctx_str).into_iter().collect();
    let norm_paths: Vec<String> = paths.iter().map(|p| hive_protocol::normalize_rel_path(p)).filter(|p| !p.is_empty()).collect();
    let mut sem_meta: std::collections::HashMap<i64, f32> = std::collections::HashMap::new();
    let mut sem_bc: std::collections::HashMap<i64, f32> = std::collections::HashMap::new();
    if !ctx_str.trim().is_empty() {
        let min_sim = crate::db::embeddings::default_min_sim(&hive.db);
        for h in crate::db::embeddings::search_embeddings(
            &hive.db,
            &ctx_str,
            &[hive_protocol::embeddings::ENTITY_BUG_CLASS],
            proj,
            true,
            24,
            min_sim,
        ) {
            if let Some(id_s) = h.entity_id.strip_prefix("meta:") {
                if let Ok(mid) = id_s.parse::<i64>() {
                    sem_meta.entry(mid).and_modify(|s| *s = s.max(h.score)).or_insert(h.score);
                }
            } else if let Some(id_s) = h.entity_id.strip_prefix("obj:") {
                if let Ok(oid) = id_s.parse::<i64>() {
                    sem_bc.entry(oid).and_modify(|s| *s = s.max(h.score)).or_insert(h.score);
                }
            }
        }
    }

    let mut metas: Vec<(i64, Value)> = bundle["meta_classes"].as_array().into_iter().flatten().map(|m| {
        let mid = m["id"].as_i64().unwrap_or(0);
        let mtoks: HashSet<String> = hive_protocol::rules::content_words(&format!("{} {} {}", s(&m["title"]), s(&m["root_invariant"]), s(&m["category"]))).into_iter().collect();
        let sem_boost = (sem_meta.get(&mid).copied().unwrap_or(0.0) * 55.0).round() as i64;
        let score = m["member_count"].as_i64().unwrap_or(1) * 10 + (shared_token_count(&ctoks, &mtoks) as i64) * 20 + sem_boost;
        (score, m.clone())
    }).collect();
    metas.sort_by_key(|(sc, _)| std::cmp::Reverse(*sc));
    let top_metas: Vec<Value> = metas.into_iter().take(limit.max(1)).map(|(_, v)| v).collect();

    let mut guards: Vec<(i64, Value)> = bundle["guards"].as_array().into_iter().flatten().filter_map(|g| {
        let pg = s(&g["path_glob"]);
        let path_match = norm_paths.is_empty() || pg.is_empty() || pg == "*" || norm_paths.iter().any(|p| hive_protocol::rules::glob_matches(&pg, p));
        if !path_match { return None; }
        let bonus = if s(&g["stage"]) == "blocking" { 50 } else { 20 };
        let gtoks: HashSet<String> = hive_protocol::rules::content_words(&format!("{} {}", s(&g["title"]), s(&g["fix_hint"]))).into_iter().collect();
        let bid = g["bug_class_id"].as_i64().unwrap_or(0);
        let mid = g["meta_class_id"].as_i64().unwrap_or(0);
        let sem = sem_bc.get(&bid).copied().unwrap_or(0.0).max(sem_meta.get(&mid).copied().unwrap_or(0.0));
        let score = bonus + (shared_token_count(&ctoks, &gtoks) as i64) * 15 + (sem * 45.0).round() as i64;
        Some((score, g.clone()))
    }).collect();
    guards.sort_by_key(|(sc, _)| std::cmp::Reverse(*sc));
    let top_guards: Vec<Value> = guards.into_iter().take(limit.max(1)).map(|(_, v)| v).collect();

    for m in &top_metas {
        let mid = m["id"].as_i64().unwrap_or(0);
        if mid > 0 {
            let _ = record_single_immune_event(hive, &json!({"event_kind":"injected","meta_class_id":mid,"harness":harness,"task_id":task_id,"detail":"context_injection"}));
        }
    }
    (top_metas, top_guards)
}

/// Formats compact session/task-start immune meta-class & lineage block (`<=400` chars).
pub fn format_task_start_immune_block(hive: &Hive, proj: &str, folder: &str, task_id: i64) -> String {
    let bundle = build_immune_bundle(hive, folder, proj);
    let block = format_immune_session_brief(&bundle);
    if !block.is_empty() {
        for m in bundle["meta_classes"].as_array().into_iter().flatten().take(3) {
            let mid = m["id"].as_i64().unwrap_or(0);
            if mid > 0 {
                let _ = record_single_immune_event(hive, &json!({"event_kind":"injected","meta_class_id":mid,"harness":"native","task_id":task_id,"detail":"task_start"}));
            }
        }
    }
    block
}

/// Evaluates active `immune_guards` against the task's scoped diff in native `check_completion_gates`,
/// recording `blocked`/`caught` `immune_events` so precision compounds automatically.
pub fn check_completion_immune_guards(
    hive: &Hive,
    task: i64,
    proj: &str,
    folder: &str,
    cwd: &Path,
    base_ref: &str,
    scoped: &[String],
) -> Result<(), (&'static str, String)> {
    let bundle = build_immune_bundle(hive, folder, proj);
    let guards = bundle["guards"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if guards.is_empty() { return Ok(()); }
    let hits = evaluate_immune_guards_on_diff(guards, cwd, base_ref, scoped);
    if hits.is_empty() { return Ok(()); }
    let mut blocking = Vec::new();
    for h in &hits {
        let kind = if h.is_blocking() { "blocked" } else { "caught" };
        let _ = record_single_immune_event(hive, &json!({
            "event_kind": kind,
            "guard_id": h.guard_id,
            "bug_class_id": h.bug_class_id,
            "meta_class_id": h.meta_class_id,
            "harness": "native",
            "task_id": task,
            "detail": format!("{}:{}", h.file, h.line),
        }));
        if h.is_blocking() { blocking.push(h.format_line()); }
    }
    if !blocking.is_empty() {
        return Err((
            "immune guard failed",
            format!(
                "Immune bug-class guard(s) blocked completion:\n{}\nFix the violation (or add `@rule-exempt:immune-<id>` with justification if genuinely false positive) and verify again.",
                blocking.iter().take(6).map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")
            ),
        ));
    }
    Ok(())
}

/// Compounding immune memory KPIs surfaced in Knowledge Base health reports.
pub fn immune_health_summary(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let avg_p = hive.db.get("select coalesce(avg(precision_ema), 1.0) as p from immune_guards where enabled=1", &[]).and_then(|r| r["p"].as_f64()).unwrap_or(1.0);
    json!({
        "meta_classes": cnt("select count(*) as n from immune_meta_classes"),
        "linked_bug_classes": cnt("select count(*) as n from bug_class_links"),
        "active_guards": cnt("select count(*) as n from immune_guards where enabled=1"),
        "blocking_guards": cnt("select count(*) as n from immune_guards where enabled=1 and stage='blocking'"),
        "shadow_guards": cnt("select count(*) as n from immune_guards where enabled=1 and stage='shadow'"),
        "retired_prose": cnt("select count(*) as n from bug_class_links where promotion_stage='retired'"),
        "total_catches": cnt("select coalesce(sum(catch_count),0) as n from immune_guards"),
        "total_false_positives": cnt("select coalesce(sum(fp_count),0) as n from immune_guards"),
        "events_total": cnt("select count(*) as n from immune_events"),
        "avg_precision_ema": (avg_p * 1000.0).round() / 1000.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use std::sync::Arc;

    fn test_hive() -> Arc<Hive> {
        Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new())
    }

    #[test]
    fn immune_consolidation_clusters_meta_classes_promotes_shadow_to_blocking_and_sunsets_prose() {
        let hive = test_hive();
        let repo = std::env::temp_dir().join(format!("hive-imm-cons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/tasks.rs"), "pub fn mark_read() { let reviewed_at = 1798500000; }\n").unwrap();
        hive.db.run(
            "insert into projects(slug,title,summary,default_nodes,status,path,updated) values('demo','Demo','','[]','active',?,1)",
            args!(repo.to_string_lossy().into_owned()),
        );
        // Two overlapping task state-machine bug classes using regex detection patterns
        let bc1 = hive.upsert_bug_class(&json!({
            "title": "No-op task update resetting reviewed_at to zero",
            "invariant": "Task pause and no-op status updates must never reset reviewed_at to zero or null.",
            "category": "code_pattern",
            "upstream_source": "src/tasks.rs",
            "sibling_sweep": ["src/state.rs", "src/lifecycle.rs"],
            "detection_pattern": r"reviewed_at\s*=\s*(0|NULL)",
            "prevention_guard": "Unit test asserting reviewed_at stays monotonic across pause writes."
        }), "demo", &repo.to_string_lossy(), 0, "end_tasks.bug_class", false).unwrap();
        let bc2 = hive.upsert_bug_class(&json!({
            "title": "Duplicate task pause update clobbering reviewed_at timestamp",
            "invariant": "Duplicate task pause status writes must preserve existing reviewed_at timestamp.",
            "category": "code_pattern",
            "upstream_source": "src/lifecycle.rs",
            "detection_pattern": r"set\s+reviewed_at\s*=\s*0",
            "prevention_guard": "Regression test for duplicate pause preserving reviewed_at."
        }), "demo", &repo.to_string_lossy(), 0, "end_tasks.bug_class", false).unwrap();
        let gid1 = bc1["immune"]["guard_id"].as_i64().unwrap();
        assert!(gid1 > 0 && bc2["immune"]["guard_id"].as_i64().unwrap() > 0);
        // Auto-seeded project_lineage from upstream_source + sibling_sweep
        assert!(!hive.matching_project_lineage("demo", &repo.to_string_lossy(), &[], 5).is_empty());
        // Redundant prose rule duplicating bc1 invariant
        let prose_rid = ops::add_rule(&hive, "Task pause and no-op status updates must never reset reviewed_at to zero or null.", "Distilled bug-class guard: No-op task update", "project:demo").unwrap();

        let cons = consolidate_immune_memory(&hive);
        assert!(cons["meta_classes_total"].as_i64().unwrap() >= 1, "cons={cons}");
        assert!(cons["guards_promoted"].as_u64().unwrap() >= 2, "cons={cons}");
        assert_eq!(cons["prose_rules_sunset"].as_u64(), Some(1), "cons={cons}");

        let g_row = hive.db.get("select stage, severity, verified_clean_repos, meta_class_id from immune_guards where id=?", args!(gid1)).unwrap();
        assert_eq!((s(&g_row["stage"]).as_str(), s(&g_row["severity"]).as_str()), ("blocking", "block"));
        assert!(g_row["verified_clean_repos"].as_i64().unwrap() >= 1 && g_row["meta_class_id"].as_i64().unwrap() > 0);
        let r_row = hive.db.get("select active, archived_at from rules where id=?", args!(prose_rid)).unwrap();
        assert_eq!(r_row["active"].as_i64(), Some(0));
        assert!(r_row["archived_at"].as_i64().unwrap() > 0);
        let link = hive.db.get("select promotion_stage from bug_class_links where bug_class_id=?", args!(bc1["id"].as_i64().unwrap())).unwrap();
        assert_eq!(s(&link["promotion_stage"]), "retired");
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn immune_precision_ema_circuit_breaker_demotes_noisy_blocking_guard() {
        let hive = test_hive();
        let bc = hive.upsert_bug_class(&json!({
            "title": "Noisy regex guard candidate",
            "invariant": "Never use unsafeEvalPattern in production request handlers.",
            "category": "code_pattern",
            "detection_pattern": r"unsafeEvalPattern\s*\(",
            "prevention_guard": "Static guard on unsafeEvalPattern.",
            "applies_globally": true
        }), "demo", "", 0, "end_tasks.bug_class", false).unwrap();
        let gid = bc["immune"]["guard_id"].as_i64().unwrap();
        // Two true catches -> eligible for shadow -> blocking promotion
        record_immune_event(&hive, &json!({"event_kind":"caught","guard_id":gid,"harness":"claude"})).unwrap();
        record_immune_event(&hive, &json!({"event_kind":"blocked","guard_id":gid,"harness":"native"})).unwrap();
        let cons = consolidate_immune_memory(&hive);
        assert_eq!(cons["guards_promoted"].as_u64(), Some(1));
        assert_eq!(s(&hive.db.get("select stage from immune_guards where id=?", args!(gid)).unwrap()["stage"]), "blocking");

        // False positive spike drives precision_ema below 0.75 -> automatic circuit-breaker demotion
        let r1 = record_immune_event(&hive, &json!({"event_kind":"false_positive","guard_id":gid,"harness":"claude","detail":"fp1"})).unwrap();
        assert_eq!(r1["demoted"], json!(false));
        let r2 = record_immune_event(&hive, &json!({"event_kind":"false_positive","guard_id":gid,"harness":"claude","detail":"fp2"})).unwrap();
        assert_eq!(r2["demoted"], json!(true));
        let g = hive.db.get("select stage, severity, fp_count, precision_ema from immune_guards where id=?", args!(gid)).unwrap();
        assert_eq!((s(&g["stage"]).as_str(), s(&g["severity"]).as_str(), g["fp_count"].as_i64()), ("shadow", "warn", Some(2)));
        assert!(g["precision_ema"].as_f64().unwrap() < 0.75);
        assert!(hive.db.get("select 1 from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='immune_guard_demoted'", &[]).is_some());
    }

    #[test]
    fn immune_bundle_external_end_task_and_native_diff_gate_enforce_end_to_end() {
        let hive = test_hive();
        let repo = std::env::temp_dir().join(format!("hive-imm-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let repo_s = repo.to_string_lossy().into_owned();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-C", &repo_s]).args(a).status().unwrap().success());
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(repo.join("src/api.rs"), "pub fn ok() { let x = 1; }\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);

        // External task ended via end_task with bug_class populates immune memory
        let ts = now();
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','claude:s1','Fix token leak',?,'direct','')", args!(ts, json!({"project":"demo","folder":repo_s}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','claude:s1','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Fix token echo bug','Fix token leak','[\"mac\"]','working',?,'external',?,?)", args!(req, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        hive.end_task(tid, &json!({
            "done": true,
            "outcome": "Root cause: raw token echoed in error logs; removed unsafeTokenEcho call and added guard.",
            "bug_class": {
                "title": "Raw token echo in error logs",
                "invariant": "Never echo raw authentication tokens via unsafeTokenEcho in error responses or logs.",
                "category": "code_pattern",
                "detection_pattern": r"unsafeTokenEcho\s*\(",
                "prevention_guard": "Regex immune guard blocking unsafeTokenEcho calls.",
                "applies_globally": true
            }
        })).unwrap();

        let bundle = build_immune_bundle(&hive, &repo_s, "demo");
        let guards = bundle["guards"].as_array().unwrap();
        assert_eq!(guards.len(), 1);
        let gid = guards[0]["id"].as_i64().unwrap();
        hive.db.run("update immune_guards set stage='blocking', severity='block' where id=?", args!(gid));

        // Introduce violation in working tree and verify native completion immune gate blocks & logs event
        std::fs::write(repo.join("src/api.rs"), "pub fn ok() { unsafeTokenEcho(tok); }\n").unwrap();
        let err = check_completion_immune_guards(&hive, tid, "demo", &repo_s, &repo, "HEAD", &["src/api.rs".into()]).unwrap_err();
        assert_eq!(err.0, "immune guard failed");
        assert!(err.1.contains("Raw token echo"));
        let blocked_n = hive.db.get("select count(*) as n from immune_events where guard_id=? and event_kind='blocked'", args!(gid)).unwrap()["n"].as_i64().unwrap();
        assert_eq!(blocked_n, 1);

        // Exempt or fix -> passes cleanly
        std::fs::write(repo.join("src/api.rs"), "pub fn ok() { let x = 2; }\n").unwrap();
        assert!(check_completion_immune_guards(&hive, tid, "demo", &repo_s, &repo, "HEAD", &["src/api.rs".into()]).is_ok());

        // Verify HTTP endpoints /api/immune/bundle and /api/immune/events directly
        hive.db.run("insert into tokens(hash, node, at) values(?, 'test', ?)", args!(crate::api::hash("tok"), now()));
        let mut hdrs = std::collections::HashMap::new();
        hdrs.insert("authorization".into(), "Bearer tok".into());
        let mut q = std::collections::HashMap::new();
        q.insert("project".into(), "demo".into());
        q.insert("folder".into(), repo_s.clone());
        let bundle_res = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/immune/bundle".into(), query: q, headers: hdrs.clone(), body: vec![], peer: "127.0.0.1:1".into() });
        assert_eq!(bundle_res.status, 200);
        let bjson: Value = serde_json::from_slice(&bundle_res.body).unwrap();
        assert_eq!(bjson["guards"].as_array().map(Vec::len), Some(1));

        let ev_res = crate::api::handle(&hive, crate::http::Req { method: "POST".into(), path: "/api/immune/events".into(), query: std::collections::HashMap::new(), headers: hdrs, body: json!({"event_kind":"prevented","guard_id":gid,"harness":"claude"}).to_string().into_bytes(), peer: "127.0.0.1:1".into() });
        assert_eq!(ev_res.status, 200);
        assert!(hive.db.get("select count(*) as n from immune_events where guard_id=? and event_kind='prevented'", args!(gid)).unwrap()["n"].as_i64() == Some(1));
        let _ = std::fs::remove_dir_all(&repo);
    }
}
