use super::corpus::project_from_scope;
use super::is_safe_embeddable_text;
use crate::db::Db;
use hive_protocol::embeddings::{
    content_hash_hex, strip_details_and_distill, ENTITY_BUG_CLASS, ENTITY_MEMORY,
    ENTITY_OWNER_PROMPT, ENTITY_RULE, ENTITY_TASK_SUMMARY,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub(super) struct PendingEmbedItem {
    pub(super) kind: &'static str,
    pub(super) id: String,
    pub(super) project: String,
    pub(super) text: String,
}

/// Collects dirty selective-corpus items across all 5 entity kinds and returns them in
/// priority-interleaved order so high-leverage kinds become live-searchable immediately.
pub(super) fn collect_pending_items(
    db: &Db,
    repo_dirs: &[(String, PathBuf)],
    model_id: &str,
) -> Vec<PendingEmbedItem> {
    let mut existing: HashMap<(String, String), (String, String, String)> = HashMap::new();
    for r in db.all(
        "select entity_kind, entity_id, project, content_hash, model_id from semantic_embeddings",
        &[],
    ) {
        existing.insert(
            (s(&r["entity_kind"]), s(&r["entity_id"])),
            (s(&r["content_hash"]), s(&r["model_id"]), s(&r["project"])),
        );
    }

    let (mut q_bug, mut q_rule, mut q_mem, mut q_task, mut q_prompt) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut push_if_dirty = |kind: &'static str, id: String, project: String, raw_text: String| {
        let clean = short(raw_text.trim(), 1200);
        if !is_safe_embeddable_text(&id, &clean) {
            return;
        }
        let proj = project.trim().to_ascii_lowercase();
        let h = content_hash_hex(&clean);
        if existing
            .get(&(kind.to_string(), id.clone()))
            .is_some_and(|(eh, em, ep)| *eh == h && *em == model_id && *ep == proj)
        {
            return;
        }
        let item = PendingEmbedItem { kind, id, project: proj, text: clean };
        match kind {
            ENTITY_BUG_CLASS => q_bug.push(item),
            ENTITY_RULE => q_rule.push(item),
            ENTITY_MEMORY => q_mem.push(item),
            ENTITY_TASK_SUMMARY => q_task.push(item),
            _ => q_prompt.push(item),
        }
    };

    // 1. owner_prompt: verbatim owner requests + deduplicated owner follow-up logs + orphan task quotes.
    let mut req_texts: HashSet<String> = HashSet::new();
    for r in db.all(
        "select id, coalesce(node,'') as node, coalesce(project,'') as project, coalesce(text,'') as text from requests where coalesce(node,'') not like 'worker:%' and coalesce(node,'') not like 'monitor:%' order by id desc limit 8000",
        &[],
    ) {
        let (id, txt) = (r["id"].as_i64().unwrap_or(0), s(&r["text"]));
        if id > 0 && !txt.trim().is_empty() && !txt.trim().eq_ignore_ascii_case("imported session") {
            req_texts.insert(txt.trim().to_string());
            push_if_dirty(ENTITY_OWNER_PROMPT, format!("req:{id}"), s(&r["project"]), txt);
        }
    }
    for l in db.all(
        "select l.id, coalesce(nullif(t.project,''), coalesce(r.project,'')) as project, l.text from log l left join tasks t on t.id=l.task_id left join requests r on r.id=l.request_id where l.who='owner' and length(trim(coalesce(l.text,'')))>=6 order by l.id desc limit 6000",
        &[],
    ) {
        let (id, txt) = (l["id"].as_i64().unwrap_or(0), s(&l["text"]));
        if id > 0 && !req_texts.contains(txt.trim()) {
            push_if_dirty(ENTITY_OWNER_PROMPT, format!("owner_log:{id}"), s(&l["project"]), txt);
        }
    }
    for t in db.all(
        "select id, coalesce(project,'') as project, coalesce(quote,'') as quote from tasks where status!='dropped' and coalesce(quote,'')!='' and lower(trim(quote))!='imported session' order by id desc limit 6000",
        &[],
    ) {
        let (id, qt) = (t["id"].as_i64().unwrap_or(0), s(&t["quote"]));
        if id > 0 && !req_texts.contains(qt.trim()) {
            req_texts.insert(qt.trim().to_string());
            push_if_dirty(ENTITY_OWNER_PROMPT, format!("task_quote:{id}"), s(&t["project"]), qt);
        }
    }

    // 2. bug_class: objects(kind='bug_class').
    for r in db.all(
        "select id, scope, title, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by id desc limit 2000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let p = project_from_scope(&s(&r["scope"]));
        let proj = if !p.is_empty() { p } else { s(&d["origin_project"]) };
        let layers = d["stack_layers"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
        let text = format!("{}. {} {} {} {} {layers}", s(&r["title"]), s(&d["invariant"]), s(&d["category"]), s(&d["upstream_source"]), s(&d["prevention_guard"]));
        push_if_dirty(ENTITY_BUG_CLASS, format!("obj:{id}"), proj, text);
    }

    // 3. memory: active memory rows + eligible structured knowledge objects.
    for r in db.all(
        "select id, tier, key, title, value, meta, fails from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by id desc limit 6000",
        &[],
    ) {
        let (id, tier) = (r["id"].as_i64().unwrap_or(0), s(&r["tier"]));
        if id <= 0 || (tier == "playbook" && r["fails"].as_i64().unwrap_or(0) >= crate::memory::STALE_FAILS) {
            continue;
        }
        let meta: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        if meta["hidden"] == true || meta["_hidden"] == true { continue; }
        let text = match tier.as_str() {
            "contact" => format!("contact {} {} {} {} {}", s(&r["key"]), s(&r["title"]), s(&meta["org"]), s(&meta["email"]), s(&r["value"])),
            "playbook" => format!("playbook {} {} {} {}", s(&r["key"]), s(&r["title"]), s(&r["value"]), s(&meta["selectors"])),
            _ => format!("{} {} {} {}", s(&meta["category"]), s(&r["key"]), s(&r["title"]), s(&r["value"])),
        };
        push_if_dirty(ENTITY_MEMORY, format!("mem:{id}"), String::new(), text);
    }
    for r in db.all(
        "select id, kind, scope, title, data_json from objects where kind in ('action_default','life_goal','knowledge_node','opportunity','note','project_lineage','life_signal') and status not in ('deleted','archived','done','dismissed') order by id desc limit 6000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let summary = crate::memory::action_default_summary(&d);
        let extra = [s(&d["rationale"]), s(&d["signal"]), s(&d["text"]), s(&d["body"]), s(&d["surface"]), s(&d["upstream_generator"])]
            .into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" ");
        let text = format!("{} {} {}. {summary} {extra}", s(&r["kind"]), s(&r["scope"]), s(&r["title"]));
        push_if_dirty(ENTITY_MEMORY, format!("obj:{id}"), project_from_scope(&s(&r["scope"])), text);
    }

    // 4. rule: active + lineage archived rules + `.hive/decisions.jsonl`.
    for r in db.all(
        "select id, text, coalesce(quote,'') as quote, coalesce(scope,'') as scope, coalesce(rationale,'') as rationale, coalesce(failure_mode,'') as failure_mode from rules where active=1 or coalesce(archived_at,0)>0 order by id desc limit 3000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        if id > 0 {
            let text = format!("{}. {} {} {}", s(&r["text"]), s(&r["rationale"]), s(&r["failure_mode"]), short(&s(&r["quote"]), 200));
            push_if_dirty(ENTITY_RULE, format!("rule:{id}"), project_from_scope(&s(&r["scope"])), text);
        }
    }
    for (slug, dir) in repo_dirs {
        for d in hive_protocol::rules::rationale::load_decisions_jsonl(dir) {
            let did = s(&d["id"]);
            if did.trim().is_empty() { continue; }
            let files = d["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
            let text = format!("{}. {} {} {files}", s(&d["decision"]), s(&d["prevents"]), s(&d["tradeoff"]));
            push_if_dirty(ENTITY_RULE, format!("decision:{slug}:{did}"), slug.clone(), text);
        }
    }

    // 5. task_summary: distilled task title + short stripped outcome (NEVER raw log rows).
    for t in db.all(
        "select id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(outcome,'') as outcome from tasks where status!='dropped' and trim(coalesce(title,''))!='' and lower(trim(coalesce(quote,'')))!='imported session' order by id desc limit 8000",
        &[],
    ) {
        let id = t["id"].as_i64().unwrap_or(0);
        if id > 0 {
            let title = s(&t["title"]);
            let out_dist = strip_details_and_distill(&s(&t["outcome"]), 320);
            let text = if out_dist.is_empty() { short(title.trim(), 240) } else { format!("{}. {out_dist}", short(title.trim(), 200)) };
            push_if_dirty(ENTITY_TASK_SUMMARY, format!("task:{id}"), s(&t["project"]), text);
        }
    }

    interleave_queues(q_bug, q_rule, q_mem, q_task, q_prompt)
}

fn interleave_queues(
    q_bug: Vec<PendingEmbedItem>,
    q_rule: Vec<PendingEmbedItem>,
    q_mem: Vec<PendingEmbedItem>,
    q_task: Vec<PendingEmbedItem>,
    q_prompt: Vec<PendingEmbedItem>,
) -> Vec<PendingEmbedItem> {
    // @synthesis: prioritize smallest high-leverage bug_class/rule corpora then round-robin interleave
    // memory, task_summary, and owner_prompt (newest first) so all 5 entity kinds become live-searchable
    // within seconds of startup without starving behind thousands of historical prompts.
    let mut queue = Vec::with_capacity(q_bug.len() + q_rule.len() + q_mem.len() + q_task.len() + q_prompt.len());
    queue.extend(q_bug);
    let (mut it_rule, mut it_mem, mut it_task, mut it_prompt) =
        (q_rule.into_iter(), q_mem.into_iter(), q_task.into_iter(), q_prompt.into_iter());
    loop {
        let mut pushed = false;
        for _ in 0..4 { if let Some(x) = it_rule.next() { queue.push(x); pushed = true; } }
        for _ in 0..2 { if let Some(x) = it_mem.next() { queue.push(x); pushed = true; } }
        for _ in 0..2 { if let Some(x) = it_task.next() { queue.push(x); pushed = true; } }
        for _ in 0..2 { if let Some(x) = it_prompt.next() { queue.push(x); pushed = true; } }
        if !pushed { break; }
    }
    queue
}
