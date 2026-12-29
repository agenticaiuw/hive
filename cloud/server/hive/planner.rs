//! Worker prompt management, request history lookup, and recurring workflow preference detection.

use super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;

pub const WORKER: &str = include_str!("../../prompts/worker.md");
pub const PROMPTS: [(&str, &str); 1] = [("worker", WORKER)];

pub fn render_prompt(template: &str, active_tags: &[String]) -> String {
    let has = |tag: &str| active_tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
    let mut out = template.to_string();
    for tag in ["mac", "windows", "phone", "browser", "desktop", "lead", "subagent"] {
        let (open, close) = (format!("{{{{#{tag}}}}}"), format!("{{{{/{tag}}}}}"));
        while let Some(s) = out.find(&open) {
            let body_start = s + open.len();
            let Some(rel_e) = out[body_start..].find(&close) else { break };
            let end = body_start + rel_e + close.len();
            let inner = if has(tag) { out[body_start..body_start + rel_e].to_string() } else { String::new() };
            out.replace_range(s..end, &inner);
        }
    }
    while out.contains("  ") { out = out.replace("  ", " "); }
    out.trim().to_string()
}

impl Hive {
    pub fn history(&self, query: &str, project: &str, before: i64, limit: i64) -> Vec<Value> {
        let cap = limit.clamp(1, 20) as usize;
        let ids_col = |sql: &str, a: &[Value], col: &str| -> Vec<i64> { self.db.all(sql, a).into_iter().filter_map(|r| r[col].as_i64()).collect() };
        let proj_ids: Option<HashSet<i64>> = (!project.is_empty()).then(|| ids_col("select distinct request_id from tasks where project=? and request_id>0 and request_id<?", args!(project, before), "request_id").into_iter().collect());
        if proj_ids.as_ref().is_some_and(HashSet::is_empty) { return vec![]; }
        let mut ids: Vec<i64> = if query.is_empty() {
            let mut v: Vec<i64> = proj_ids.as_ref().map(|s| s.iter().copied().collect()).unwrap_or_else(|| ids_col("select id from requests where id<? order by id desc limit ?", args!(before, cap as i64), "id"));
            v.sort_unstable_by(|a, b| b.cmp(a));
            v.dedup();
            v
        } else {
            let mut cands: HashSet<i64> = ids_col("select id from requests where id<? and instr(lower(text),lower(?))>0 order by id desc limit 200", args!(before, query), "id").into_iter().collect();
            cands.extend(ids_col("select distinct request_id from log where who='owner' and request_id>0 and request_id<? and instr(lower(text),lower(?))>0", args!(before, query), "request_id"));
            let tids = ids_col("select distinct task_id from log where who='owner' and task_id>0 and instr(lower(text),lower(?))>0", args!(query), "task_id");
            for chunk in tids.chunks(200) {
                let sql = format!("select distinct request_id from tasks where id in ({}) and request_id>0 and request_id<?", vec!["?"; chunk.len()].join(","));
                let mut p: Vec<Value> = chunk.iter().map(|&id| json!(id)).collect();
                p.push(json!(before));
                cands.extend(ids_col(&sql, &p, "request_id"));
            }
            if let Some(set) = &proj_ids { cands.retain(|id| set.contains(id)); }
            let mut lex_ids: Vec<i64> = cands.into_iter().collect();
            lex_ids.sort_unstable_by(|a, b| b.cmp(a));

            // Hybrid semantic recall across owner prompts & distilled task summaries fused via RRF.
            let min_sim = crate::db::embeddings::default_min_sim(&self.db);
            let vec_hits = crate::db::embeddings::search_embeddings(
                &self.db,
                query,
                &[hive_protocol::embeddings::ENTITY_OWNER_PROMPT, hive_protocol::embeddings::ENTITY_TASK_SUMMARY],
                project,
                project.is_empty(),
                60,
                min_sim,
            );
            let mut sem_ids: Vec<i64> = Vec::new();
            let mut push_sem = |rid: i64| {
                if rid > 0 && rid < before && proj_ids.as_ref().is_none_or(|set| set.contains(&rid)) && !sem_ids.contains(&rid) {
                    sem_ids.push(rid);
                }
            };
            for h in vec_hits {
                if let Some(id_s) = h.entity_id.strip_prefix("req:") {
                    if let Ok(rid) = id_s.parse::<i64>() { push_sem(rid); }
                } else if let Some(id_s) = h.entity_id.strip_prefix("owner_log:") {
                    if let Ok(lid) = id_s.parse::<i64>() {
                        if let Some(row) = self.db.get("select coalesce(nullif(l.request_id,0), coalesce(t.request_id,0)) as rid from log l left join tasks t on t.id=l.task_id where l.id=?", args!(lid)) {
                            push_sem(row["rid"].as_i64().unwrap_or(0));
                        }
                    }
                } else if let Some(id_s) = h.entity_id.strip_prefix("task:").or_else(|| h.entity_id.strip_prefix("task_quote:")) {
                    if let Ok(tid) = id_s.parse::<i64>() {
                        if let Some(row) = self.db.get("select request_id from tasks where id=?", args!(tid)) {
                            push_sem(row["request_id"].as_i64().unwrap_or(0));
                        }
                    }
                }
            }
            if sem_ids.is_empty() {
                lex_ids
            } else if lex_ids.is_empty() {
                sem_ids
            } else {
                hive_protocol::embeddings::rrf_fuse(&[(&lex_ids, 1.0), (&sem_ids, 0.9)], 60.0)
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect()
            }
        };
        let mut out = Vec::with_capacity(cap);
        let order_rank: std::collections::HashMap<i64, usize> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        ids.truncate(cap * 2);
        for chunk in ids.chunks(200) {
            let need = cap - out.len();
            if need == 0 { break; }
            let sql = format!("select r.id,r.at,r.node,r.text,(select json_group_array(json_object('id',t.id,'title',t.title,'project',t.project,'status',t.status,'outcome',t.outcome)) from tasks t where t.request_id=r.id) as tasks from requests r where r.id in ({})", vec!["?"; chunk.len()].join(","));
            let p: Vec<Value> = chunk.iter().map(|&id| json!(id)).collect();
            let mut batch = self.db.all(&sql, &p);
            batch.sort_by_key(|r| order_rank.get(&r["id"].as_i64().unwrap_or(0)).copied().unwrap_or(usize::MAX));
            for mut r in batch.into_iter().take(need) {
                r["tasks"] = serde_json::from_str(&s(&r["tasks"])).unwrap_or(json!([]));
                r["followups"] = json!(self.db.all("select id,task_id,at,text from log where request_id=? and who='owner' union select l.id,l.task_id,l.at,l.text from tasks t join log l on l.task_id=t.id where t.request_id=? and l.who='owner' order by id desc limit 20", args!(r["id"].clone(), r["id"].clone())));
                out.push(r);
            }
        }
        out
    }

    fn prompt_key(name: &str) -> &str {
        if name == "agent" {
            "worker"
        } else {
            name
        }
    }

    pub fn prompt(&self, name: &str) -> Option<String> {
        let key = Self::prompt_key(name);
        let own = PROMPTS.iter().find(|p| p.0 == key)?.1;
        let custom =
            std::fs::read_to_string(self.state.join(format!("{key}.md"))).ok().filter(|t| !t.trim().is_empty());
        Some(custom.unwrap_or_else(|| own.into()))
    }

    pub fn prompt_for(&self, name: &str, active_nodes: &[String]) -> String {
        let raw = self.prompt(name).unwrap_or_default();
        let mut tags: Vec<String> = active_nodes.iter().map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect();
        if tags.iter().any(|t| t == "mac" || t == "windows") { tags.push("desktop".into()); }
        if name == "worker" && !tags.iter().any(|t| t == "lead" || t == "subagent") { tags.push("lead".into()); }
        render_prompt(&raw, &tags)
    }

    pub(crate) fn recurring_workflow_preference_hint(&self, prompt: &str, current_agent_id: i64, current_task_id: i64, folder: &str, project: &str) -> Option<String> {
        self.recurring_workflow_preference_hint_with_req(prompt, current_agent_id, current_task_id, 0, folder, project)
    }

    fn recurring_workflow_preference_hint_with_req(&self, prompt: &str, current_agent_id: i64, current_task_id: i64, current_request_id: i64, folder: &str, project: &str) -> Option<String> {
        let verifiers_cue = hive_protocol::rules::verifiers::detect_implicit_workflow_preference(prompt);
        let custom_stem = if verifiers_cue.is_none() { hive_protocol::rules::verifiers::extract_workflow_directive_stem(prompt) } else { None };
        if verifiers_cue.is_none() && custom_stem.is_none() { return None; }

        let tokens = |v: &str| v.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric() && c != '-').map(|w| w.trim_matches('-')).filter(|w| w.len() >= 3).fold(Vec::<String>::new(), |mut a, w| { if !a.iter().any(|x| x == w) { a.push(w.into()); } a });
        let overlap = |a: &[String], b: &[String], jac: bool| -> f64 {
            if a.is_empty() || b.is_empty() { return 0.0; }
            let inter = a.iter().filter(|x| b.iter().any(|y| x == &y || (x.len() >= 5 && y.len() >= 5 && (x.starts_with(y.as_str()) || y.starts_with(x.as_str()))) || (x.len() >= 4 && y.len() >= 4 && (x.strip_suffix('s') == Some(y.as_str()) || y.strip_suffix('s') == Some(x.as_str()))))).count();
            inter as f64 / (if jac { a.len() + b.len() - inter } else { a.len() }).max(1) as f64
        };
        let stem_toks = custom_stem.as_deref().map(tokens).unwrap_or_default();
        if ops::rules_for(self, &[], "", "", folder, project).into_iter().any(|r| {
            let rt = s(&r["text"]); if rt.trim().is_empty() { return false; }
            let r_toks = tokens(&rt);
            match verifiers_cue {
                Some(c) => ops::is_duplicate_rule(&rt, c.suggested_rule) || hive_protocol::rules::verifiers::detect_implicit_workflow_preference(&rt).is_some_and(|rc| rc.kind == c.kind) || overlap(&tokens(c.label), &r_toks, false) >= 0.60,
                None => ops::is_duplicate_rule(&rt, custom_stem.as_deref().unwrap_or("")) || overlap(&stem_toks, &r_toks, false) >= 0.60,
            }
        }) { return None; }
        let mut excl_reqs: HashSet<i64> = (current_request_id > 0).then_some(current_request_id).into_iter().collect();
        if current_agent_id > 0 || current_task_id > 0 { excl_reqs.extend(self.db.all("select distinct request_id from tasks where request_id>0 and ((?>0 and agent_id=?) or (?>0 and id=?))", args!(current_agent_id, current_agent_id, current_task_id, current_task_id)).into_iter().filter_map(|r| r["request_id"].as_i64())); }
        let matches = |txt: &str| match verifiers_cue { Some(c) => hive_protocol::rules::verifiers::detect_implicit_workflow_preference(txt).is_some_and(|m| m.kind == c.kind), None => hive_protocol::rules::verifiers::extract_workflow_directive_stem(txt).is_some_and(|o| overlap(&stem_toks, &tokens(&o), true) >= 0.60) };
        let (cutoff, mut prior, mut matched_reqs, mut projects) = (now() - 30 * 86_400_000, HashSet::new(), HashSet::new(), HashSet::new());
        let eff_proj = ops::resolve_project(self, folder, project); if !eff_proj.trim().is_empty() { projects.insert(eff_proj); }
        for row in self.db.all("select l.agent_id, l.task_id, l.request_id, l.text, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.who='owner' and l.at>=? order by l.id desc limit 240", args!(cutoff)) {
            let (aid, tid, rid) = (row["agent_id"].as_i64().unwrap_or(0), row["task_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
            if (current_agent_id > 0 && aid == current_agent_id) || (current_task_id > 0 && tid == current_task_id) || (rid > 0 && excl_reqs.contains(&rid)) || !matches(&s(&row["text"])) { continue; }
            let skey = if aid > 0 { format!("a:{aid}") } else if tid > 0 { format!("t:{tid}") } else if rid > 0 { format!("r:{rid}") } else { continue };
            prior.insert(skey); if rid > 0 { matched_reqs.insert(rid); }
            let p = s(&row["project"]).trim().to_string(); if !p.is_empty() { projects.insert(p); }
        }
        for row in self.db.all("select id, text from requests where at>=? and node not like 'monitor:#%' order by id desc limit 120", args!(cutoff)) {
            let rid = row["id"].as_i64().unwrap_or(0); if rid <= 0 || excl_reqs.contains(&rid) || matched_reqs.contains(&rid) || !matches(&s(&row["text"])) { continue; }
            let trows = self.db.all("select id, coalesce(agent_id,0) as agent_id, coalesce(project,'') as p from tasks where request_id=?", args!(rid)); matched_reqs.insert(rid);
            if trows.iter().any(|t| { let (ta, ti) = (t["agent_id"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(0)); (ta > 0 && prior.contains(&format!("a:{ta}"))) || (ti > 0 && prior.contains(&format!("t:{ti}"))) }) { continue; }
            prior.insert(format!("r:{rid}")); if let Some(p) = trows.iter().map(|t| s(&t["p"]).trim().to_string()).find(|p| !p.is_empty()) { projects.insert(p); }
        }
        if prior.is_empty() { return None; }
        let (total, ts) = (prior.len() + 1, now());
        let cue_kind = verifiers_cue.map(|c| c.kind.to_string()).unwrap_or_else(|| format!("stem:{}", custom_stem.as_deref().unwrap_or("")));
        let mut proj_vec: Vec<String> = projects.into_iter().collect(); proj_vec.sort();
        if self.db.get("select 1 from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='workflow_preference_signal' and json_extract(data_json,'$.cue_kind')=? and updated>=? limit 1", args!(cue_kind.clone(), ts - 86_400_000)).is_none() {
            let summary = verifiers_cue.map(|c| format!("Recurring workflow preference ({}) across {total} sessions", c.label)).unwrap_or_else(|| format!("Recurring workflow directive (\"{}\") across {total} sessions", custom_stem.as_deref().unwrap_or("")));
            let scope = if folder.trim().is_empty() { String::new() } else { format!("folder:{}", folder.trim()) };
            let data = json!({"event_kind":"workflow_preference_signal","cue_kind":cue_kind,"session_count":total,"projects":proj_vec,"summary":short(&summary,240),"at":ts});
            self.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'open',?,?,?,?)", args!(scope, short(&format!("workflow_preference_signal: {summary}"), 120), data.to_string(), ts, ts));
            self.db.run("delete from objects where kind='hive_event' and id not in (select id from objects where kind='hive_event' order by id desc limit 200)", &[]);
        }
        Some(match verifiers_cue {
            Some(c) => format!("Recurring workflow preference noticed across {total} sessions ({}) with no saved rule yet: follow it here and consider offering to save it as a standing rule via add_rule (ask before global scope=\"\" if cross-project).", c.label),
            None => format!("Recurring owner workflow directive noticed across {total} sessions (\"{}\") with no saved rule yet: follow it here and consider offering to save it as a standing rule via add_rule.", custom_stem.as_deref().unwrap_or("")),
        })
    }
}
