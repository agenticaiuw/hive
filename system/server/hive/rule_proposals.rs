//! Non-blocking rule proposals, counterfactual dry-run evaluation, and Glass-Box activation.
use crate::{args, db::{now, rules_ops}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use hive_rules::{dry_run_rule, DryRunOptions};
use serde_json::{json, Value};
use std::path::PathBuf;

pub(crate) fn merge_when_meta(body: &Value, ex_cmd: &str, ex_when: &str, clear: bool) -> (String, String) {
    let mut when = body.get("when").and_then(Value::as_object).cloned()
        .or_else(|| body.get("when").and_then(Value::as_str).filter(|t| !t.trim().is_empty()).and_then(|r| serde_json::from_str::<Value>(r).ok()?.as_object().cloned()))
        .or_else(|| (!clear).then(|| serde_json::from_str::<Value>(ex_when).ok().and_then(|v| v.as_object().cloned())).flatten())
        .unwrap_or_default();
    if let Some(pg) = body.get("path_glob").and_then(Value::as_str) {
        if pg.trim().is_empty() { when.remove("path_glob"); when.remove("diff_glob"); } else { when.insert("path_glob".into(), json!(pg.trim())); }
    }
    let mut cmd = body.get("check_cmd").and_then(Value::as_str).map(|c| c.trim().to_string()).unwrap_or_else(|| if clear { String::new() } else { ex_cmd.trim().into() });
    if let Some(vs) = body.get("verifier_snippet").and_then(Value::as_object) {
        let kind = vs.get("kind").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
        if matches!(kind.as_str(), "command" | "shell" | "shell_check") {
            if let Some(c) = vs.get("cmd").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty()) { cmd = c.into(); }
            when.remove("check");
        } else if !kind.is_empty() && kind != "none" { when.insert("check".into(), Value::Object(vs.clone())); } else { when.remove("check"); }
    }
    (cmd, if when.is_empty() { String::new() } else { Value::Object(when).to_string() })
}

fn resolve_repo_for_scope(hive: &Hive, scope: &str) -> Option<PathBuf> {
    let sc = scope.trim();
    if let Some(f) = sc.strip_prefix("folder:").map(str::trim) { let p = PathBuf::from(f); if p.is_dir() { return Some(p); } }
    if let Some(proj) = sc.strip_prefix("project:").map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(p) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(coalesce(path,''))!=''", args!(proj)).map(|r| PathBuf::from(s(&r["path"]))).filter(|p| p.is_dir()) { return Some(p); }
        if let Ok(p) = hive.project_dir(proj) { if p.is_dir() { return Some(p); } }
        if proj.eq_ignore_ascii_case("hive") { if let Some(r) = hive.repo.clone().filter(|p| p.is_dir()) { return Some(r); } }
    }
    hive.repo.clone().filter(|p| p.is_dir()).or_else(|| hive.db.all("select path from projects where coalesce(status,'active')!='archived' and trim(coalesce(path,''))!='' order by updated desc limit 8", &[]).into_iter().map(|r| PathBuf::from(s(&r["path"]))).find(|p| p.is_dir()))
}

fn run_dry_run(hive: &Hive, rule: &Value, scope: &str, run_cmd: bool, max_commits: usize) -> Value {
    let mut rep = dry_run_rule(rule, resolve_repo_for_scope(hive, scope).as_deref(), DryRunOptions { max_commits: max_commits.clamp(1, 50), max_files: 400, run_check_cmd: run_cmd, timeout_secs: 15 });
    let matches: Vec<Value> = ["commit_hits", "file_hits"].into_iter().flat_map(|k| rep[k].as_array().cloned().unwrap_or_default()).take(25).collect();
    rep["matches"] = json!(matches);
    if rep["clean"] == json!(false) && rep["false_positive_count"].as_u64().unwrap_or(0) == 0 { rep["error"] = rep["summary"].clone(); }
    rep
}

pub fn hydrate_proposed_rule(r: Value) -> Value {
    let mut out = rules_ops::hydrate_rule(r);
    if let Ok(w) = serde_json::from_str::<Value>(&s(&out["when_json"])) {
        if w.is_object() {
            if let Some(pg) = w["path_glob"].as_str().or_else(|| w["diff_glob"].as_str()) { out["path_glob"] = json!(pg); }
            out["when"] = w;
        }
    }
    out["updated"] = out["at"].clone();
    let (tid, src) = (out["origin_task_id"].as_i64().unwrap_or(0), { let su = s(&out["source_url"]); if !su.is_empty() { su } else { s(&out["source_kind"]) } });
    if tid > 0 || !src.is_empty() { out["origin"] = json!({"task_id": tid, "source": src, "context": short(&s(&out["quote"]), 120)}); }
    out
}

pub fn count_proposed_rules(hive: &Hive) -> i64 {
    hive.db.get("select count(*) as n from rules where active=0 and status='proposed' and coalesce(archived_at,0)=0 and coalesce(code,'')='' and lower(trim(coalesce(source_kind,'')))!='bug_class'", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0)
}

pub fn list_proposed_rules_filtered(hive: &Hive, folder: &str, project: &str, include_dev: bool) -> Vec<Value> {
    let (fl, pl) = (folder.trim().to_ascii_lowercase(), project.trim().to_ascii_lowercase());
    let sql = if include_dev {
        "select * from rules where active=0 and status='proposed' and coalesce(archived_at,0)=0 and coalesce(code,'')='' order by at desc, id desc limit 200"
    } else {
        "select * from rules where active=0 and status='proposed' and coalesce(archived_at,0)=0 and coalesce(code,'')='' and lower(trim(coalesce(source_kind,'')))!='bug_class' order by at desc, id desc limit 200"
    };
    hive.db.all(sql, &[]).into_iter().filter(|r| {
        if fl.is_empty() && pl.is_empty() { return true; }
        let sc = s(&r["scope"]).trim().to_ascii_lowercase();
        sc.is_empty() || (!pl.is_empty() && sc == format!("project:{pl}")) || (!fl.is_empty() && sc.strip_prefix("folder:").is_some_and(|v| fl.starts_with(v) || v.starts_with(&fl)))
    }).map(hydrate_proposed_rule).collect()
}

pub fn list_proposed_rules(hive: &Hive, folder: &str, project: &str) -> Vec<Value> {
    list_proposed_rules_filtered(hive, folder, project, false)
}

pub fn propose_rule(hive: &Hive, body: &Value) -> Result<Value, String> {
    let text = { let t = s(&body["text"]); if !t.trim().is_empty() { t } else { s(&body["rule"]) } };
    let text = text.trim();
    if text.is_empty() { return Err("Give non-empty rule `text` to stage a proposal.".into()); }
    let scope = ops::validate_scope(hive, &s(&body["scope"]))?;
    let quote = { let q = s(&body["quote"]); if !q.trim().is_empty() { q } else { s(&body["source_quote"]) } };
    let (cmd, wj) = merge_when_meta(body, "", "", false);
    let (rat, fm, tr, ns) = (s(&body["rationale"]).trim().to_string(), s(&body["failure_mode"]).trim().to_string(), s(&body["tradeoff"]).trim().to_string(), s(&body["namespace"]).trim().to_string());
    let (sk, su, sq, otid) = (s(&body["source_kind"]).trim().to_string(), s(&body["source_url"]).trim().to_string(), if !s(&body["source_quote"]).trim().is_empty() { s(&body["source_quote"]) } else { quote.clone() }, body["origin_task_id"].as_i64().unwrap_or(0));
    if let Some(ex) = hive.db.all("select id, text from rules where active=1 and (trim(coalesce(scope,''))='' or lower(scope)=lower(?))", args!(scope.as_str())).into_iter().find(|r| rules_ops::is_duplicate_rule(&s(&r["text"]), text)) {
        return Ok(json!({"id": ex["id"], "status": "active", "already_active": true}));
    }
    let (ts, dr) = (now(), run_dry_run(hive, &json!({"text":text,"scope":scope,"check_cmd":cmd,"when_json":wj}), &scope, false, 20));
    let (dr_s, mode) = (dr.to_string(), hive_rules::infer_enforcement_mode(text, ""));
    if let Some(ex) = hive.db.all("select id, text from rules where active=0 and status='proposed' and coalesce(archived_at,0)=0 and lower(scope)=lower(?)", args!(scope.as_str())).into_iter().find(|r| rules_ops::is_duplicate_rule(&s(&r["text"]), text)) {
        let eid = ex["id"].as_i64().unwrap_or(0);
        hive.db.run("update rules set text=?, quote=case when ?!='' then ? else quote end, check_cmd=case when ?!='' then ? else check_cmd end, when_json=case when ?!='' then ? else when_json end, rationale=case when ?!='' then ? else rationale end, failure_mode=case when ?!='' then ? else failure_mode end, tradeoff=case when ?!='' then ? else tradeoff end, dry_run_json=?, at=? where id=?", args!(text, quote.as_str(), quote.as_str(), cmd.as_str(), cmd.as_str(), wj.as_str(), wj.as_str(), rat.as_str(), rat.as_str(), fm.as_str(), fm.as_str(), tr.as_str(), tr.as_str(), dr_s.as_str(), ts, eid));
        hive.bump();
        return Ok(json!({"id": eid, "status": "proposed", "deduplicated": true, "dry_run": dr, "rule": hive.db.get("select * from rules where id=?", args!(eid)).map(hydrate_proposed_rule).unwrap_or(Value::Null)}));
    }
    let rid = hive.db.run("insert into rules(text,quote,scope,check_cmd,when_json,enforcement_mode,rationale,origin_task_id,failure_mode,tradeoff,namespace,source_kind,source_url,source_quote,at,active,status,archived_at,dry_run_json) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,0,'proposed',0,?)", args!(text, quote.as_str(), scope.as_str(), cmd.as_str(), wj.as_str(), mode, rat.as_str(), otid, fm.as_str(), tr.as_str(), ns.as_str(), sk.as_str(), su.as_str(), sq.as_str(), ts, dr_s.as_str()));
    if rid <= 0 { return Err("Could not stage rule proposal.".into()); }
    hive.bump();
    Ok(json!({"id": rid, "status": "proposed", "deduplicated": false, "dry_run": dr, "rule": hive.db.get("select * from rules where id=?", args!(rid)).map(hydrate_proposed_rule).unwrap_or(Value::Null)}))
}

/// Internal coding `bug_class` records remain internal agent objects and never auto-stage user-facing rule proposals.
pub fn maybe_stage_from_bug_class(_hive: &Hive, _spec: &Value, _scope: &str, _origin_tid: i64) -> Option<Value> {
    None
}

fn patch_candidate(hive: &Hive, row: &Value, patch: &Value) -> Result<(String, String, String, String), String> {
    let text = patch.get("text").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| s(&row["text"]));
    let scope = match patch.get("scope").and_then(Value::as_str) { Some(sc) => ops::validate_scope(hive, sc)?, None => s(&row["scope"]) };
    let (cmd, wj) = merge_when_meta(patch, &s(&row["check_cmd"]), &s(&row["when_json"]), patch.get("when").is_some() || patch.get("check_cmd").is_some());
    Ok((text, scope, cmd, wj))
}

pub fn edit_rule_proposal(hive: &Hive, id: i64, patch: &Value) -> Result<Value, String> {
    let row = hive.db.get("select * from rules where id=? and active=0 and status='proposed' and coalesce(archived_at,0)=0", args!(id)).ok_or_else(|| format!("No proposed rule #{id}."))?;
    let (text, scope, cmd, wj) = patch_candidate(hive, &row, patch)?;
    let dr = run_dry_run(hive, &json!({"id":id,"text":text,"scope":scope,"check_cmd":cmd,"when_json":wj}), &scope, false, 20);
    hive.db.run("update rules set text=?, scope=?, check_cmd=?, when_json=?, dry_run_json=?, at=? where id=?", args!(text, scope, cmd, wj, dr.to_string(), now(), id));
    hive.bump();
    Ok(json!({"ok":true,"id":id,"dry_run":dr,"rule":hive.db.get("select * from rules where id=?", args!(id)).map(hydrate_proposed_rule).unwrap_or(Value::Null)}))
}

pub fn dry_run_proposal(hive: &Hive, id: i64, patch: &Value) -> Result<Value, String> {
    let row = hive.db.get("select * from rules where id=? and coalesce(archived_at,0)=0", args!(id)).ok_or_else(|| format!("No rule #{id}."))?;
    let (text, scope, cmd, wj) = patch_candidate(hive, &row, patch)?;
    let mut dr = run_dry_run(hive, &json!({"id":id,"text":text,"scope":scope,"check_cmd":cmd,"when_json":wj}), &scope, true, patch["max_commits"].as_u64().unwrap_or(20) as usize);
    hive.db.run("update rules set dry_run_json=? where id=?", args!(dr.to_string(), id));
    hive.bump();
    dr["ok"] = json!(true); dr["id"] = json!(id); Ok(dr)
}

pub fn confirm_rule_proposal(hive: &Hive, id: i64, patch: &Value) -> Result<Value, String> {
    let row = hive.db.get("select * from rules where id=? and active=0 and status='proposed' and coalesce(archived_at,0)=0", args!(id)).ok_or_else(|| format!("No proposed rule #{id}."))?;
    let (text, scope, cmd, wj) = patch_candidate(hive, &row, patch)?;
    if text.is_empty() { return Err("Rule text cannot be empty.".into()); }
    let dr = run_dry_run(hive, &json!({"id":id,"text":text,"scope":scope,"check_cmd":cmd,"when_json":wj}), &scope, !cmd.is_empty(), 20);
    if (dr["false_positive_count"].as_u64().unwrap_or(0) > 0 || dr["check_cmd_passed"] == json!(false)) && patch["acknowledge_hits"] != true && patch["force"] != true {
        hive.db.run("update rules set dry_run_json=? where id=?", args!(dr.to_string(), id)); hive.bump();
        return Err(format!("Counterfactual dry-run blocked activation ({}). Refine the check/scope or pass acknowledge_hits=true to activate anyway.", s(&dr["summary"])));
    }
    let (mode, w_val) = (hive_rules::infer_enforcement_mode(&text, &s(&row["enforcement_mode"])), serde_json::from_str::<Value>(&wj).unwrap_or(Value::Null));
    let (vk, vc): (String, String) = w_val["check"].as_object().map(|c| (c.get("kind").and_then(Value::as_str).unwrap_or("").into(), Value::Object(c.clone()).to_string())).or_else(|| hive_rules::verifiers::compile_verifier_for_rule(&text).map(|(k, c)| (k.into(), c.to_string()))).unwrap_or_default();
    hive.db.run("update rules set text=?, scope=?, check_cmd=?, when_json=?, enforcement_mode=?, verifier_kind=?, verifier_config=?, dry_run_json=?, active=1, status='active', archived_at=0, at=? where id=?", args!(text.as_str(), scope.as_str(), cmd.as_str(), wj.as_str(), mode, vk.as_str(), vc.as_str(), dr.to_string(), now(), id));
    let act = hive.db.get("select * from rules where id=?", args!(id)).unwrap_or(row);
    crate::db::embeddings::index_rule_row(&hive.db, &act);
    crate::hive::manager::emit_event(hive, "rule_added", &scope, id, &text);
    hive.bump();
    let slug: String = text.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let mut rj = json!({"id":format!("custom.{}", short(&slug, 36)),"severity":"block","summary":text,"when":{"events":["stop"]}});
    if let Some(pg) = w_val["path_glob"].as_str().filter(|p| !p.is_empty()) { rj["when"]["diff_glob"] = json!(pg); }
    if w_val["check"].is_object() { rj["check"] = w_val["check"].clone(); } else if !cmd.is_empty() { rj["check"] = json!({"kind":"command","cmd":cmd}); }
    Ok(json!({"ok":true,"id":id,"rule":rules_ops::hydrate_rule(act),"dry_run":dr,"rules_json_entry":rj}))
}

pub fn dismiss_rule_proposal(hive: &Hive, id: i64) -> Result<Value, String> {
    if hive.db.get("select 1 from rules where id=? and active=0 and status='proposed' and coalesce(archived_at,0)=0", args!(id)).is_none() { return Err(format!("No proposed rule #{id}.")); }
    hive.db.run("update rules set active=0, status='dismissed', archived_at=0 where id=?", args!(id));
    hive.bump(); Ok(json!({"ok":true,"id":id,"status":"dismissed"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::{manager, Engine}};
    #[test]
    fn proposal_lifecycle_isolation_dry_run_guard_and_bug_class_staging() {
        let dir = std::env::temp_dir().join(format!("hive-prop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        git(&["init", "-q"]); git(&["config", "user.name", "t"]); git(&["config", "user.email", "t@example.com"]);
        std::fs::write(dir.join("src/a.rs"), "pub fn run() { noisy_legacy_call(); }\n").unwrap();
        git(&["add", "."]); git(&["commit", "-qm", "seed"]);
        let hive = Hive::new(Db::open(":memory:"), dir.join("st"), Some(dir.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let p1 = propose_rule(&hive, &json!({"text":"Never call `noisy_legacy_call()`","scope":"","path_glob":"**/*.rs","verifier_snippet":{"kind":"diff_ban","added_literals":["noisy_legacy_call"]}})).unwrap();
        let pid = p1["id"].as_i64().unwrap();
        assert_eq!((p1["status"].as_str(), p1["dry_run"]["clean"].as_bool(), count_proposed_rules(&hive)), (Some("proposed"), Some(false), 1));
        assert!(p1["dry_run"]["matches"].as_array().is_some_and(|a| !a.is_empty()) && ops::rules_for(&hive, &[], "", "", "", "").is_empty() && manager::archived_items(&hive)["rules"].as_array().unwrap().is_empty() && hive.db.get("select 1 from semantic_embeddings where entity_id=?", args!(format!("rule:{pid}"))).is_none());
        let dup = propose_rule(&hive, &json!({"text":"Never call `noisy_legacy_call()`","scope":""})).unwrap();
        assert_eq!((dup["id"].as_i64(), dup["deduplicated"].as_bool()), (Some(pid), Some(true)));
        assert!(confirm_rule_proposal(&hive, pid, &json!({})).unwrap_err().contains("Counterfactual dry-run blocked"));
        assert_eq!(edit_rule_proposal(&hive, pid, &json!({"text":"Never call `clean_future_ban()`","path_glob":"**/*.rs","when":{"check":{"kind":"diff_ban","added_literals":["clean_future_ban"]}}})).unwrap()["dry_run"]["clean"], json!(true));
        let dr = dry_run_proposal(&hive, pid, &json!({"check_cmd":"true"})).unwrap();
        assert_eq!((&dr["clean"], &dr["check_cmd_passed"]), (&json!(true), &json!(true)));
        let act = confirm_rule_proposal(&hive, pid, &json!({"text":"Never call `clean_future_ban()`","check_cmd":"true","path_glob":"**/*.rs","when":{"check":{"kind":"diff_ban","added_literals":["clean_future_ban"]}}})).unwrap();
        assert_eq!((act["ok"].as_bool(), count_proposed_rules(&hive), ops::rules_for(&hive, &[], "", "", "", "").len()), (Some(true), 0, 1));
        assert!(hive.db.get("select 1 from semantic_embeddings where entity_id=?", args!(format!("rule:{pid}"))).is_some());
        let p2 = propose_rule(&hive, &json!({"text":"Dismissible proposal","scope":""})).unwrap()["id"].as_i64().unwrap();
        assert_eq!(dismiss_rule_proposal(&hive, p2).unwrap()["status"], json!("dismissed"));
        assert!(manager::archived_items(&hive)["rules"].as_array().unwrap().is_empty() && count_proposed_rules(&hive) == 0);
        assert!(maybe_stage_from_bug_class(&hive, &json!({"title":"Wildcard","invariant":"Avoid wildcard regex patterns everywhere","detection_pattern":"foo*bar"}), "global", 1).is_none());
        assert!(maybe_stage_from_bug_class(&hive, &json!({"title":"Literal","invariant":"Never call legacyBadToken in handlers","detection_pattern":"legacyBadToken","prevention_guard":"unit test"}), "global", 1).is_none());
        assert!(maybe_stage_from_bug_class(&hive, &json!({"title":"Explicit","prevent_next_time":"Always guard internal exit codes","check_cmd":"true"}), "global", 1).is_none());
        let legacy = propose_rule(&hive, &json!({"text":"Legacy internal bug_class proposal","scope":"","source_kind":"bug_class"})).unwrap();
        assert_eq!((legacy["status"].as_str(), count_proposed_rules(&hive), list_proposed_rules(&hive, "", "").len(), list_proposed_rules_filtered(&hive, "", "", true).len()), (Some("proposed"), 0, 0, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn api_rules_proposals_dry_run_triage_state_and_native_add_rule() {
        let dir = std::env::temp_dir().join(format!("hive-prop-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        git(&["init", "-q"]); git(&["config", "user.name", "t"]); git(&["config", "user.email", "t@example.com"]);
        std::fs::write(dir.join("src/a.rs"), "pub fn run() { old_bad_api(); }\n").unwrap();
        git(&["add", "."]); git(&["commit", "-qm", "seed"]);
        let hive = Hive::new(Db::open(":memory:"), dir.join("st"), Some(dir.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into());
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash("tok"), "t", now()));
        let call = |m: &str, path: &str, q: &[(&str, &str)], body: Option<Value>| -> (u16, Value) {
            let r = crate::api::handle(&hive, crate::http::Req { method: m.into(), path: path.into(), query: q.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(), headers: [("authorization".into(), "Bearer tok".into()), ("host".into(), "127.0.0.1:8790".into())].into(), body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(), peer: "127.0.0.1:1".into() });
            (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        };
        let (st, cr) = call("POST", "/api/rules", &[], Some(json!({"status":"proposed","text":"Never call `old_bad_api()`","scope":"","path_glob":"**/*.rs","verifier_snippet":{"kind":"diff_ban","added_literals":["old_bad_api"]}})));
        let pid = cr["id"].as_i64().unwrap();
        assert_eq!((st, cr["status"].as_str(), call("GET", "/api/rules", &[], None).1.as_array().unwrap().len(), call("GET", "/api/rules", &[("status","proposed")], None).1.as_array().unwrap().len()), (200, Some("proposed"), 0, 1));
        assert_eq!(call("GET", "/api/state", &[], None).1["rules_review_counts"]["proposed"], json!(1));
        assert_eq!(call("POST", &format!("/api/rules/{pid}/confirm"), &[], Some(json!({}))).0, 400);
        assert_eq!(call("PUT", &format!("/api/rules/{pid}"), &[], Some(json!({"text":"Never call `future_bad_api()`","path_glob":"**/*.rs","verifier_snippet":{"kind":"diff_ban","added_literals":["future_bad_api"]}}))).0, 200);
        assert_eq!(call("POST", &format!("/api/rules/{pid}/dry-run"), &[], Some(json!({"check_cmd":"true"}))).1["clean"], json!(true));
        assert_eq!(call("POST", &format!("/api/rules/{pid}/confirm"), &[], Some(json!({"check_cmd":"true"}))).0, 200);
        assert_eq!((call("GET", "/api/rules", &[], None).1.as_array().unwrap().len(), call("GET", "/api/state", &[], None).1["rules_review_counts"]["proposed"].as_i64()), (1, Some(0)));
        let nat = hive.tool_inner("add_rule", &json!({"text":"Avoid raw sleeps in tests","quote":"avoid raw sleeps","scope":"","status":"proposed"}), 0, 0).unwrap();
        assert!(s(&nat).contains("Staged non-blocking rule proposal #") && count_proposed_rules(&hive) == 1);
        let d_id = list_proposed_rules(&hive, "", "")[0]["id"].as_i64().unwrap();
        assert_eq!(call("POST", &format!("/api/rules/{d_id}/dismiss"), &[], Some(json!({}))).0, 200);
        let _ = propose_rule(&hive, &json!({"text":"Internal OOM exit code invariant","scope":"","source_kind":"bug_class"})).unwrap();
        assert_eq!((call("GET", "/api/rules", &[("status","proposed")], None).1.as_array().unwrap().len(), call("GET", "/api/rules", &[("status","proposed"),("include_dev","1")], None).1.as_array().unwrap().len(), call("GET", "/api/state", &[], None).1["rules_review_counts"]["proposed"].as_i64()), (0, 1, Some(0)));
        hive.db.run("insert into rules(text,quote,scope,at,active,status) values('Always verify responsive mobile layout before shipping','q','',1,1,'active'),('Always verify responsive mobile layouts before shipping','q','',2,1,'active')", &[]);
        let tri = call("GET", "/api/rules/triage", &[], None).1;
        let cid = s(&tri["clusters"][0]["id"]);
        assert!(tri["total"].as_u64().unwrap() >= 1 && call("POST", "/api/rules/triage/resolve", &[], Some(json!({"cluster_id":cid,"action":"keep"}))).0 == 200);
        assert!(!call("GET", "/api/rules/triage", &[], None).1["clusters"].as_array().unwrap().iter().any(|c| s(&c["id"]) == cid));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
