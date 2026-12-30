//! Rule provenance grounding and rule-reversal oscillation conflict guards.

use super::scope::is_duplicate_rule;
use crate::{
    args,
    db::{now, Db},
};
use hive_protocol::{short, str_val as s};
use serde_json::Value;

fn collect_owner_prompt_corpus(db: &Db, task_id: i64, replaces: i64, include_global: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |txt: String| {
        let t = txt.trim();
        if !t.is_empty() {
            out.push(t.to_string());
        }
    };
    if task_id > 0 {
        if let Some(t) = db.get(
            "select request_id, coalesce(thread_root_id,0) as thread_root_id, coalesce(quote,'') as quote, coalesce(mode,'') as mode from tasks where id=?",
            args!(task_id),
        ) {
            let (rid, root_id) = (t["request_id"].as_i64().unwrap_or(0), t["thread_root_id"].as_i64().unwrap_or(0));
            if s(&t["mode"]) != "subagent" {
                push(s(&t["quote"]));
            }
            if rid > 0 {
                if let Some(r) = db.get(
                    "select text, coalesce(node,'') as node, coalesce(context,'') as context from requests where id=?",
                    args!(rid),
                ) {
                    let node = s(&r["node"]);
                    if !node.starts_with("worker:") && !node.starts_with("monitor:") {
                        push(s(&r["text"]));
                    }
                    if let Ok(ctx) = serde_json::from_str::<Value>(&s(&r["context"])) {
                        let ptid = ctx["parent_task_id"].as_i64().unwrap_or(0);
                        if ptid > 0 {
                            for l in db.all(
                                "select text from log where task_id=? and who='owner' order by id desc limit 80",
                                args!(ptid),
                            ) {
                                push(s(&l["text"]));
                            }
                            if let Some(pr) = db.get(
                                "select r.text, coalesce(r.node,'') as node from tasks t join requests r on r.id=t.request_id where t.id=?",
                                args!(ptid),
                            ) {
                                let pnode = s(&pr["node"]);
                                if !pnode.starts_with("worker:") && !pnode.starts_with("monitor:") {
                                    push(s(&pr["text"]));
                                }
                            }
                        }
                    }
                }
                for l in db.all(
                    "select text from log where request_id=? and who='owner' order by id desc limit 80",
                    args!(rid),
                ) {
                    push(s(&l["text"]));
                }
            }
            for l in db.all(
                "select text from log where (task_id=? or (?2>0 and task_id=?2)) and who='owner' order by id desc limit 100",
                args!(task_id, root_id),
            ) {
                push(s(&l["text"]));
            }
        }
    }
    if replaces > 0 {
        if let Some(old) = db.get(
            "select coalesce(quote,'') as quote, coalesce(source_quote,'') as source_quote, coalesce(origin_task_id,0) as origin_task_id from rules where id=?",
            args!(replaces),
        ) {
            push(s(&old["source_quote"]));
            push(s(&old["quote"]));
            let otid = old["origin_task_id"].as_i64().unwrap_or(0);
            if otid > 0 && otid != task_id {
                for l in db.all(
                    "select text from log where task_id=? and who='owner' order by id desc limit 40",
                    args!(otid),
                ) {
                    push(s(&l["text"]));
                }
            }
        }
    }
    if include_global {
        for l in db.all("select text from log where who='owner' order by id desc limit 400", &[]) {
            push(s(&l["text"]));
        }
        for r in db.all(
            "select text from requests where coalesce(node,'') not like 'worker:%' and coalesce(node,'') not like 'monitor:%' order by id desc limit 400",
            &[],
        ) {
            push(s(&r["text"]));
        }
    }
    out
}

pub(super) fn verify_rule_provenance(
    db: &Db,
    prov: &hive_protocol::rules::NormalizedProvenance,
    task_id: i64,
    replaces: i64,
) -> Result<(), String> {
    if prov.source_kind == "system" {
        return Ok(());
    }
    let local = collect_owner_prompt_corpus(db, task_id, replaces, false);
    let matches_corpus = |corpus: &[String]| {
        if prov.source_kind == "external_reference" {
            hive_protocol::rules::external_reference_grounded_in_corpus(&prov.source_url, &prov.source_quote, corpus)
        } else {
            hive_protocol::rules::quote_grounded_in_corpus(&prov.source_quote, corpus)
        }
    };
    if !local.is_empty() && matches_corpus(&local) {
        return Ok(());
    }
    let global = collect_owner_prompt_corpus(db, task_id, replaces, true);
    if global.is_empty() || matches_corpus(&global) {
        return Ok(());
    }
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
            .iter()
            .any(|p| low.contains(p));
    let pos = ["allow ", "directly", "direct ", "solo", "always ", "enable ", "restore ", "permit ", "prefer ", "keep "]
        .iter()
        .any(|p| low.contains(p));
    (neg, pos)
}

pub(super) fn check_rule_reversal_conflict(
    db: &Db,
    scope: &str,
    text: &str,
    replaces: i64,
    synthesis_note: &str,
) -> Result<Option<i64>, String> {
    let cutoff = now().saturating_sub(30 * 86_400_000);
    let rows = db.all(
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
        if is_act && replaces == 0 && is_duplicate_rule(&otext, text) {
            continue;
        }
        let old_toks = hive_protocol::rules::content_words(&otext);
        let inter = new_toks
            .iter()
            .filter(|w| {
                old_toks.iter().any(|ow| {
                    hive_protocol::rules::word_stem_eq(ow, w)
                        || (ow.len().min(w.len()) >= 6 && ow.bytes().zip(w.bytes()).take_while(|(a, b)| a == b).count() >= 5)
                })
            })
            .count();
        let min_l = new_toks.len().min(old_toks.len());
        let sem_thresh = if crate::db::embeddings::active_embedder_info(db).1 == crate::db::embeddings::MINILM_MODEL_ID {
            0.38f32
        } else {
            0.46f32
        };
        let topic_hit = hive_protocol::rules::prose_tokens_overlap(&new_toks, &old_toks)
            || (min_l >= 3 && inter >= 3 && (inter as f64 / min_l as f64) >= 0.5)
            || crate::db::embeddings::text_similarity(db, text, &otext) >= sem_thresh;
        if !topic_hit && replaces != oid {
            continue;
        }
        let (old_neg, old_pos) = rule_polarity(&otext);
        let reverses = (old_neg && !new_neg && new_pos) || (new_neg && !old_neg && old_pos);
        let reverts_superseded = !is_act && r["superseded_by"].as_i64().unwrap_or(0) > 0 && is_duplicate_rule(&otext, text);
        if reverses || reverts_superseded {
            if is_act && active_conflict.is_none() {
                active_conflict = Some(oid);
            }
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
