//! Batched project lead annotation for `/api/state` project lists.
use super::dedupe::norm_path;
use crate::args;
use crate::domain::project::is_named_project;
use crate::hive::Hive;
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashMap;

fn rep_task_status_rank(status: &str, needs_is_error: i64) -> u8 {
    match status {
        "working" => 0,
        "open" => 1,
        "queued" => 2,
        "idle" => 3,
        "waiting_on" => 4,
        "done" => 5,
        "needs" if needs_is_error != 0 => 6,
        "needs" => 8,
        _ => 7,
    }
}

type RepTaskKey = (u8, u8, u8, std::cmp::Reverse<i64>, std::cmp::Reverse<i64>);

fn rep_task_sort_key(
    tid: i64,
    mode: &str,
    agent_task_id: i64,
    status: &str,
    needs_is_error: i64,
    updated: i64,
) -> RepTaskKey {
    let is_checklist = mode == "checklist";
    let is_owner_needs = status == "needs" && needs_is_error == 0;
    let mode_rank = u8::from(is_checklist);
    let root_rank = u8::from(!(!is_checklist && agent_task_id > 0 && tid == agent_task_id && !is_owner_needs));
    let status_rank = rep_task_status_rank(status, needs_is_error);
    (mode_rank, root_rank, status_rank, std::cmp::Reverse(updated), std::cmp::Reverse(tid))
}

/// Annotates each project row with its resolved `lead_agent_id` and `lead_task_id`
/// using batched queries instead of N per-project full-table scans.
pub fn annotate_projects_with_leads(hive: &Hive, projects: &mut [Value]) -> HashMap<String, (i64, i64)> {
    let mut map = HashMap::new();
    for p in projects.iter_mut() {
        p["lead_agent_id"] = json!(0);
        p["lead_task_id"] = json!(0);
    }
    if projects.is_empty() {
        return map;
    }
    // Load stored DB project metadata (canonical slug, title, path, lead_agent_id) in one query
    // so alias matching and persistence match `resolve_project_lead` without per-project queries
    // or spurious writes for inferred non-DB projects.
    let db_proj_rows = hive.db.all(
        "select slug, coalesce(title,'') as title, coalesce(path,'') as path, coalesce(lead_agent_id,0) as lid from projects",
        &[],
    );
    let mut db_by_slug: HashMap<String, (String, String, String, i64)> = HashMap::new();
    for r in db_proj_rows {
        let slug = s(&r["slug"]).trim().to_string();
        if slug.is_empty() { continue; }
        db_by_slug.insert(
            slug.to_ascii_lowercase(),
            (slug, s(&r["title"]).trim().to_string(), norm_path(&s(&r["path"])), r["lid"].as_i64().unwrap_or(0)),
        );
    }
    struct ProjMeta {
        idx: usize,
        canon: String,
        slug_low: String,
        title_low: String,
        path_low: String,
        stored_row: Option<i64>,
    }
    let mut metas: Vec<ProjMeta> = Vec::with_capacity(projects.len());
    for (idx, p) in projects.iter().enumerate() {
        let raw_slug = s(&p["slug"]).trim().to_string();
        if raw_slug.is_empty() { continue; }
        let raw_low = raw_slug.to_ascii_lowercase();
        let (canon, title, path, stored_row) = if let Some((cs, ct, cp, lid)) = db_by_slug.get(&raw_low) {
            (cs.clone(), ct.clone(), cp.clone(), Some(*lid))
        } else {
            let raw_np = norm_path(&raw_slug).to_ascii_lowercase();
            if let Some((cs, ct, cp, lid)) = db_by_slug.values().find(|(_, ct, cp, _)| {
                (!ct.is_empty() && ct.to_ascii_lowercase() == raw_low)
                    || (!cp.is_empty() && cp.to_ascii_lowercase() == raw_np)
            }) {
                (cs.clone(), ct.clone(), cp.clone(), Some(*lid))
            } else {
                (raw_slug.clone(), s(&p["title"]).trim().to_string(), norm_path(&s(&p["path"])), None)
            }
        };
        if !is_named_project(&canon) { continue; }
        metas.push(ProjMeta {
            idx,
            slug_low: canon.to_ascii_lowercase(),
            title_low: title.to_ascii_lowercase(),
            path_low: path.to_ascii_lowercase(),
            canon,
            stored_row,
        });
    }
    if metas.is_empty() {
        return map;
    }
    // Single batched scan for all candidate (project, agent_id) aggregates across the entire DB.
    let agg_rows = hive.db.all(
        r#"select lower(trim(t.project)) as proj,
                  t.agent_id,
                  sum(case when not (t.status='needs' and coalesce(t.needs_is_error,0)!=0) then 1 else 0 end) as non_err,
                  max(case
                      when t.status='needs' and coalesce(t.needs_is_error,0)=0 then 4
                      when t.status='working' or coalesce(a.status,'')='working' then 3
                      when t.status in ('open','queued','idle','waiting_on') then 2
                      when t.status='done' then 1
                      else 0
                  end) as prio,
                  count(*) as task_count,
                  max(coalesce(t.updated, t.at, 0)) as latest,
                  max(t.id) as max_tid
           from tasks t
           left join agents a on a.id=t.agent_id
           left join requests r on r.id=t.request_id
           where trim(coalesce(t.project,''))!=''
             and t.agent_id>0
             and t.status!='dropped'
             and coalesce(t.assignee,'agent')!='owner'
             and coalesce(t.quote,'')!='Imported session'
             and coalesce(a.role,'')!='subagent'
             and coalesce(t.mode,'worker')!='subagent'
             and (t.request_id=0 or (
                 (instr(coalesce(r.context,''), 'parent_task_id')=0 or coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0)
                 and (instr(coalesce(r.context,''), 'monitor_task')=0 or coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0)
                 and (instr(coalesce(r.context,''), 'handoff_from')=0 or trim(coalesce(json_extract(r.context,'$.handoff_from'),''))='')
             ))
           group by lower(trim(t.project)), t.agent_id"#,
        &[],
    );
    let matches_proj = |raw_proj: &str, m: &ProjMeta| -> bool {
        raw_proj == m.slug_low
            || (!m.title_low.is_empty() && raw_proj == m.title_low)
            || (!m.path_low.is_empty() && norm_path(raw_proj) == m.path_low)
    };
    let mut chosen_by_meta: Vec<Option<(i64, i64)>> = vec![None; metas.len()];
    let mut chosen_aids: Vec<i64> = Vec::new();
    for (mi, meta) in metas.iter().enumerate() {
        let mut by_agent: HashMap<i64, (i64, i64, i64, i64, i64)> = HashMap::new();
        for r in &agg_rows {
            let rp = s(&r["proj"]);
            if !matches_proj(&rp, meta) { continue; }
            let aid = r["agent_id"].as_i64().unwrap_or(0);
            if aid <= 0 { continue; }
            let (non_err, prio, cnt, latest, max_tid) = (
                r["non_err"].as_i64().unwrap_or(0),
                r["prio"].as_i64().unwrap_or(0),
                r["task_count"].as_i64().unwrap_or(0),
                r["latest"].as_i64().unwrap_or(0),
                r["max_tid"].as_i64().unwrap_or(0),
            );
            by_agent
                .entry(aid)
                .and_modify(|e| { e.0 += non_err; e.1 = e.1.max(prio); e.2 += cnt; e.3 = e.3.max(latest); e.4 = e.4.max(max_tid); })
                .or_insert((non_err, prio, cnt, latest, max_tid));
        }
        if by_agent.is_empty() { continue; }
        let mut cands: Vec<(i64, i64, i64, i64, i64, i64)> = by_agent
            .into_iter()
            .map(|(aid, (non_err, prio, cnt, latest, max_tid))| (aid, if non_err > 0 { 0 } else { 1 }, prio, cnt, latest, max_tid))
            .collect();
        let prio_tier = |p: i64| if p >= 3 { 2 } else if p >= 2 { 1 } else { 0 };
        cands.sort_by(|a, b| {
            a.1.cmp(&b.1).then_with(|| prio_tier(b.2).cmp(&prio_tier(a.2)))
                .then_with(|| (b.3 >= 3).cmp(&(a.3 >= 3)))
                .then_with(|| b.2.cmp(&a.2)).then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.4.cmp(&a.4)).then_with(|| b.0.cmp(&a.0))
        });
        let stored = meta.stored_row.unwrap_or(0);
        let (top_err, top_prio) = (cands[0].1, cands[0].2);
        let chosen = if stored > 0 {
            cands.iter().find(|c| {
                c.0 == stored && c.1 <= top_err && if top_prio >= 3 { c.2 >= top_prio } else { c.2 >= top_prio || c.2 >= 2 || c.3 >= 3 }
            }).unwrap_or(&cands[0])
        } else { &cands[0] };
        if chosen.0 > 0 {
            chosen_by_meta[mi] = Some((chosen.0, chosen.5));
            if !chosen_aids.contains(&chosen.0) { chosen_aids.push(chosen.0); }
        }
    }
    let mut tasks_by_agent: HashMap<i64, Vec<(String, i64, RepTaskKey)>> = HashMap::new();
    for chunk in chosen_aids.chunks(200) {
        let in_list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let sql = format!(
            "select t.agent_id, lower(trim(t.project)) as proj, t.id, coalesce(t.mode,'worker') as mode, coalesce(a.task_id,0) as agent_task_id, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.updated, t.at, 0) as upd from tasks t left join agents a on a.id=t.agent_id where t.agent_id in ({in_list}) and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and trim(coalesce(t.project,''))!=''"
        );
        for r in hive.db.all(&sql, &[]) {
            let (aid, tid) = (r["agent_id"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0));
            if aid <= 0 || tid <= 0 { continue; }
            let key = rep_task_sort_key(
                tid, &s(&r["mode"]), r["agent_task_id"].as_i64().unwrap_or(0),
                &s(&r["status"]), r["needs_is_error"].as_i64().unwrap_or(0), r["upd"].as_i64().unwrap_or(0),
            );
            tasks_by_agent.entry(aid).or_default().push((s(&r["proj"]), tid, key));
        }
    }
    for (mi, meta) in metas.iter().enumerate() {
        let Some((aid, fallback_tid)) = chosen_by_meta[mi] else { continue };
        let rep_tid = tasks_by_agent.get(&aid).into_iter().flatten()
            .filter(|(rp, _, _)| matches_proj(rp, meta))
            .min_by_key(|x| x.2).map(|x| x.1).unwrap_or(fallback_tid);
        if rep_tid <= 0 { continue; }
        if meta.stored_row.is_some_and(|cur| cur != aid) {
            hive.db.run("update projects set lead_agent_id=? where lower(slug)=lower(?)", args!(aid, meta.canon.clone()));
        }
        let key = s(&projects[meta.idx]["slug"]).to_ascii_lowercase();
        projects[meta.idx]["lead_agent_id"] = json!(aid);
        projects[meta.idx]["lead_task_id"] = json!(rep_tid);
        map.insert(key, (aid, rep_tid));
    }
    map
}
