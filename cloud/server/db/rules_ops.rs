//! Rule CRUD, repo `rules.json` loading, exposure/ack telemetry, and usage attribution.

use crate::{
    args,
    db::{now, objects, Db},
    domain::Actor,
};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::path::Path;

mod guards;
mod scope;
mod telemetry;

use guards::{check_rule_reversal_conflict, verify_rule_provenance};
use scope::quote_requests_global;
pub(crate) use scope::validate_scope;
pub use scope::{hydrate_rule, is_duplicate_rule, resolve_rule_scope, rule_is_noisy, rules_for};
pub use telemetry::{
    override_rule, record_context_inject, record_rule_acks, record_rule_exposures,
    record_rule_telemetry, record_telemetry_event, telemetry_usage,
};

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

pub fn add_rule(db: &Db, repo: Option<&Path>, text: &str, quote: &str, scope: &str) -> Result<i64, String> {
    add_rule_replacing(db, repo, text, quote, scope, 0)
}

#[allow(clippy::too_many_arguments)]
pub fn add_rule_in_folder(
    db: &Db,
    repo: Option<&Path>,
    text: &str,
    quote: &str,
    scope: &str,
    folder: &str,
    owner_confirmed_global: bool,
    replaces: i64,
) -> Result<(i64, String, Option<String>), String> {
    add_rule_in_folder_with_rationale(db, repo, text, quote, scope, folder, owner_confirmed_global, replaces, RuleRationale::default())
}

#[allow(clippy::too_many_arguments)]
pub fn add_rule_in_folder_with_rationale(
    db: &Db,
    repo: Option<&Path>,
    text: &str,
    quote: &str,
    scope: &str,
    folder: &str,
    owner_confirmed_global: bool,
    replaces: i64,
    meta: RuleRationale<'_>,
) -> Result<(i64, String, Option<String>), String> {
    let (mut eff_scope, mut note) = resolve_rule_scope(scope, folder, quote, owner_confirmed_global);
    if eff_scope.is_empty() && scope.trim().is_empty() && !owner_confirmed_global && !quote_requests_global(quote) {
        if let Some(canon) = repo.map(|p| hive_protocol::canonical_folder(&p.to_string_lossy())).filter(|s| !s.is_empty()) {
            eff_scope = hive_protocol::rules::canonical_project_scope_from_folder(&canon, &crate::db::project_paths(db))
                .unwrap_or_else(|| format!("folder:{canon}"));
            note = Some(format!("Scoped to {eff_scope} (not global); confirm with owner via ask_owner and pass owner_confirmed_global=true only if it applies across all projects."));
        }
    }
    let saved_scope = validate_scope(db, repo, &eff_scope)?;
    Ok((add_rule_replacing_with_rationale(db, repo, text, quote, &saved_scope, replaces, meta)?, saved_scope, note))
}

pub fn add_rule_replacing(db: &Db, repo: Option<&Path>, text: &str, quote: &str, scope: &str, replaces: i64) -> Result<i64, String> {
    add_rule_replacing_with_rationale(db, repo, text, quote, scope, replaces, RuleRationale::default())
}

pub fn add_rule_replacing_with_rationale(
    db: &Db,
    repo: Option<&Path>,
    text: &str,
    quote: &str,
    scope: &str,
    replaces: i64,
    meta: RuleRationale<'_>,
) -> Result<i64, String> {
    let text = text.trim();
    let prov = hive_protocol::rules::normalize_provenance(meta.source_kind, meta.source_url, quote, meta.source_quote, !meta.enforce_provenance)?;
    let quote = prov.source_quote.as_str();
    if text.is_empty() {
        return Err("give the rule and the owner's exact words".into());
    }
    let namespace = hive_protocol::rules::normalize_namespace(meta.namespace)?;
    let scope = validate_scope(db, repo, scope)?;
    if meta.enforce_provenance {
        verify_rule_provenance(db, &prov, meta.origin_task_id, replaces)?;
    }
    let active_conflict = check_rule_reversal_conflict(db, &scope, text, replaces, meta.synthesis_note)?;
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
        for row in db.all("select id, text from rules where active=1 and lower(scope)=lower(?) order by id", args!(scope)) {
            if is_duplicate_rule(&s(&row["text"]), text) {
                let id = row["id"].as_i64().unwrap_or(0);
                let allow_dg = i64::from(meta.allow_downgrade);
                db.run(
                    "update rules set text=?, quote=?, enforcement_mode=?, verifier_kind=case when ?!='' or ?=1 then ? else verifier_kind end, verifier_config=case when ?!='' or ?=1 then ? else verifier_config end, rationale=case when ?!='' then ? else rationale end, failure_mode=case when ?!='' then ? else failure_mode end, tradeoff=case when ?!='' then ? else tradeoff end, origin_task_id=case when coalesce(origin_task_id,0)=0 and ?>0 then ? else origin_task_id end, namespace=case when ?!='' then ? else namespace end, source_kind=case when ?!='' then ? else source_kind end, source_url=case when ?!='' then ? else source_url end, source_quote=?, at=? where id=?",
                    args!(text, quote, mode, v_kind, allow_dg, v_kind, v_kind, allow_dg, v_cfg, eff_rat, eff_rat, fm, fm, tr, tr, meta.origin_task_id, meta.origin_task_id, namespace, namespace, prov.source_kind, prov.source_kind, prov.source_url, prov.source_url, prov.source_quote, now(), id),
                );
                if let Some(rr) = db.get("select * from rules where id=?", args!(id)) {
                    crate::db::embeddings::index_rule_row(db, &rr);
                }
                db.bump();
                return Ok(id);
            }
        }
    }
    let supersede_target = if replaces > 0 && db.get("select 1 from rules where id=?", args!(replaces)).is_some() {
        Some(replaces)
    } else if !meta.synthesis_note.trim().is_empty() {
        active_conflict
    } else {
        None
    };
    let (mut inherited_check_cmd, mut inherited_when_json) = (String::new(), String::new());
    if !meta.allow_downgrade {
        if let Some(old_id) = supersede_target {
            if let Some(old_row) = db.get(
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
    let rid = db.run(
        "insert into rules(text, quote, scope, check_cmd, when_json, enforcement_mode, verifier_kind, verifier_config, rationale, origin_task_id, failure_mode, tradeoff, namespace, source_kind, source_url, source_quote, at) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        args!(text, quote, scope, inherited_check_cmd, inherited_when_json, mode, v_kind, v_cfg, eff_rat, meta.origin_task_id, fm, tr, namespace, prov.source_kind, prov.source_url, prov.source_quote, ts),
    );
    if rid <= 0 {
        return Err("Hive could not save this rule.".into());
    }
    if let Some(old_id) = supersede_target.filter(|&n| n > 0 && n != rid) {
        db.run("update rules set active=0, status='archived', archived_at=?, superseded_by=? where id=?", args!(ts, rid, old_id));
        if let Some(old_row) = db.get("select * from rules where id=?", args!(old_id)) {
            crate::db::embeddings::index_rule_row(db, &old_row);
        }
        objects::prune_stale_decisions_db(db);
    }
    if let Some(new_row) = db.get("select * from rules where id=?", args!(rid)) {
        crate::db::embeddings::index_rule_row(db, &new_row);
    }
    db.log_row(0, 0, 0, "hive", &format!("New rule R{rid} [{scope}]: {text}"));
    objects::emit_event_db(db, "rule_added", &scope, rid, text);
    db.bump();
    Ok(rid)
}

pub fn update_rule(db: &Db, repo: Option<&Path>, actor: Actor, id: i64, text: Option<&str>, scope: Option<&str>) -> Result<Value, String> {
    if !actor.is_control_plane() {
        return Err("Only the owner or orchestrator can edit rules.".into());
    }
    let ex = db.get("select * from rules where id=? and active=1", args!(id)).ok_or_else(|| format!("no active rule R{id}"))?;
    let next_text = text.map(str::trim).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| s(&ex["text"]));
    let next_scope = match scope { Some(sc) => validate_scope(db, repo, sc)?, None => s(&ex["scope"]) };
    db.run("update rules set text=?, scope=?, at=? where id=?", args!(next_text, next_scope, now(), id));
    let updated = db.get("select * from rules where id=?", args!(id)).unwrap_or(ex);
    crate::db::embeddings::index_rule_row(db, &updated);
    db.bump();
    Ok(updated)
}

pub fn set_rule_meta(db: &Db, id: i64, check_cmd: &str, when: &Value) {
    if id <= 0 {
        return;
    }
    let cmd = check_cmd.trim();
    let wj = match when {
        Value::String(s) => s.trim().to_string(),
        other if other.is_object() && !other.as_object().unwrap().is_empty() => other.to_string(),
        _ => String::new(),
    };
    if !cmd.is_empty() || !wj.is_empty() {
        db.run(
            "update rules set check_cmd=case when ?!='' then ? else check_cmd end, when_json=case when ?!='' then ? else when_json end where id=?",
            args!(cmd, cmd, wj, wj, id),
        );
        db.bump();
    }
}
