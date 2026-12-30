//! Secondary (non-lead) project subagent listing under a project's canonical Lead Agent.
use super::dedupe::{first_nonempty, project_aliases};
use super::resolve::resolve_project_lead;
use super::super::session_naming::clean_agent_topic;
use crate::{args, db::now, domain::project::is_named_project, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

/// Surfaces ALL secondary (non-lead) project agents and agentless tasks (including
/// errored `needs` / failed `launch_agent` runs) as subagent entries under that project's
/// Lead Agent so nothing is lost and everything lives under Subagents with full logs.
pub fn project_secondary_subagents(hive: &Hive, task: &Value, nodes: &[Value]) -> Vec<Value> {
    let (canon, title, path) = project_aliases(hive, &s(&task["project"]));
    if !is_named_project(&canon) {
        return Vec::new();
    }
    let Some((lead_aid, lead_tid)) = resolve_project_lead(hive, &canon) else {
        return Vec::new();
    };
    let tid_aid = task["agent_id"].as_i64().unwrap_or(0);
    if tid_aid != lead_aid {
        return Vec::new();
    }
    let mut out = Vec::new();

    // 1. Secondary agents in the same named project (`agent_id > 0 && agent_id != lead_aid`).
    let rows = hive.db.all(
        r#"select t.agent_id,
            coalesce(a.session_title,'') as agent_session_title,
            coalesce(a.name,'') as agent_name,
            coalesce(a.role,'') as agent_role,
            coalesce(a.kind,'') as agent_kind,
            coalesce(nullif(a.model,''), nullif(max(t.model),''), '') as model,
            coalesce(nullif(a.effort,''), nullif(max(t.effort),''), '') as effort,
            max(coalesce(t.updated, t.at, 0)) as latest,
            count(*) as task_count,
            coalesce(
                (select pt.id from tasks pt
                 where pt.agent_id=t.agent_id
                   and (lower(trim(pt.project))=lower(?1)
                        or (?2!='' and lower(trim(pt.project))=lower(?2))
                        or (?3!='' and lower(rtrim(trim(pt.project),'/'))=lower(?3)))
                   and pt.status!='dropped'
                   and coalesce(pt.assignee,'agent')!='owner'
                 order by case pt.status when 'needs' then 0 when 'working' then 1 when 'open' then 2 when 'queued' then 3 when 'idle' then 4 when 'waiting_on' then 5 else 6 end,
                          coalesce(pt.updated, pt.at, 0) desc, pt.id desc limit 1),
                max(t.id)
            ) as rep_tid
           from tasks t
           left join agents a on a.id=t.agent_id
           where (lower(trim(t.project))=lower(?1)
                  or (?2!='' and lower(trim(t.project))=lower(?2))
                  or (?3!='' and lower(rtrim(trim(t.project),'/'))=lower(?3)))
             and t.agent_id>0
             and t.agent_id!=?4
             and t.status!='dropped'
             and coalesce(t.assignee,'agent')!='owner'
             and coalesce(t.quote,'')!='Imported session'
             and (coalesce(a.role,'')='subagent' or coalesce(t.mode,'worker')!='external' or (t.status='needs' and coalesce(t.needs_is_error,0)!=0))
           group by t.agent_id
           order by latest desc
           limit 50"#,
        args!(canon.clone(), title.clone(), path.clone(), lead_aid),
    );
    for r in rows {
        let aid = r["agent_id"].as_i64().unwrap_or(0);
        let rep_tid = r["rep_tid"].as_i64().unwrap_or(0);
        if aid <= 0 || rep_tid <= 0 {
            continue;
        }
        let Some(rep) = hive.db.get(
            "select t.*, case when t.status='working' and a.status='idle' then 'idle' else t.status end as eff_status from tasks t left join agents a on a.id=t.agent_id where t.id=?",
            args!(rep_tid),
        ) else {
            continue;
        };
        let exp_title = s(&r["agent_session_title"]);
        let name = if !exp_title.trim().is_empty() {
            short(exp_title.trim(), 72)
        } else {
            clean_agent_topic(&s(&rep["title"]))
        };
        let log_txt = hive
            .db
            .get(
                "select text from log where (agent_id=?1 or task_id=?2) and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1",
                args!(aid, rep_tid),
            )
            .map(|l| s(&l["text"]))
            .unwrap_or_default();
        let (out_s, why_s, prog_s, need_s) = (
            s(&rep["outcome"]),
            s(&rep["why"]),
            s(&rep["progress"]),
            s(&rep["need"]),
        );
        let sr = first_nonempty(&[&log_txt, &out_s, &why_s, &prog_s, &need_s]);
        let dev = crate::domain::task_device_label(&rep, nodes);
        let is_err = crate::ops::is_needs_error_row(&rep);
        let has_apr = crate::ops::has_pending_approval(hive, aid, rep_tid);
        let nk = if has_apr { "owner" } else { crate::ops::row_needs_kind(&rep, true) };
        let raw_st = s(&rep["eff_status"]);
        let st = if is_err {
            "error".to_string()
        } else if raw_st.is_empty() {
            s(&rep["status"])
        } else {
            raw_st
        };
        let human_req = st == "needs" && (has_apr || nk == "owner");
        out.push(json!({
            "id": format!("agent-{aid}"),
            "kind": "project_subagent",
            "task_id": rep_tid,
            "agent_id": aid,
            "name": if name.is_empty() { "Subagent".into() } else { name },
            "status": st,
            "needs_is_error": is_err,
            "needs_kind": nk,
            "has_pending_approval": has_apr,
            "human_required": human_req,
            "why": short(why_s.trim(), 320),
            "need": short(crate::ops::summary_text(&need_s), 500),
            "model": s(&r["model"]),
            "effort": s(&r["effort"]),
            "has_history": true,
            "prompt": s(&rep["quote"]),
            "summary": crate::ops::summary_text(sr),
            "activity": crate::ops::summary_text(sr),
            "device": dev,
            "started_at": rep["started_at"].as_i64().unwrap_or(0),
            "at": rep["at"].as_i64().unwrap_or(0),
            "updated": r["latest"].as_i64().unwrap_or_else(now),
        }));
    }

    // 2. Agentless secondary tasks (e.g. failed `launch_agent` tasks that errored before an agent row was created).
    let orphan_rows = hive.db.all(
        r#"select t.*
           from tasks t
           where (lower(trim(t.project))=lower(?1)
                  or (?2!='' and lower(trim(t.project))=lower(?2))
                  or (?3!='' and lower(rtrim(trim(t.project),'/'))=lower(?3)))
             and coalesce(t.agent_id,0)=0
             and t.id!=?4
             and t.status!='dropped'
             and coalesce(t.assignee,'agent')!='owner'
             and coalesce(t.mode,'worker')!='checklist'
             and coalesce(t.quote,'')!='Imported session'
           order by coalesce(t.updated, t.at, 0) desc, t.id desc
           limit 30"#,
        args!(canon, title, path, lead_tid),
    );
    for t in orphan_rows {
        let tid = t["id"].as_i64().unwrap_or(0);
        if tid <= 0 {
            continue;
        }
        let name = clean_agent_topic(&s(&t["title"]));
        let log_txt = hive
            .db
            .get(
                "select text from log where task_id=? and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1",
                args!(tid),
            )
            .map(|l| s(&l["text"]))
            .unwrap_or_default();
        let (out_s, why_s, prog_s, need_s) = (
            s(&t["outcome"]),
            s(&t["why"]),
            s(&t["progress"]),
            s(&t["need"]),
        );
        let sr = first_nonempty(&[&log_txt, &out_s, &why_s, &prog_s, &need_s]);
        let is_err = crate::ops::is_needs_error_row(&t);
        let has_apr = crate::ops::has_pending_approval(hive, 0, tid);
        let nk = if has_apr { "owner" } else { crate::ops::row_needs_kind(&t, true) };
        let st = if is_err { "error".to_string() } else { s(&t["status"]) };
        let human_req = st == "needs" && (has_apr || nk == "owner");
        out.push(json!({
            "id": format!("task-{tid}"),
            "kind": "project_subagent",
            "task_id": tid,
            "agent_id": 0,
            "name": if name.is_empty() { "Subagent".into() } else { name },
            "status": st,
            "needs_is_error": is_err,
            "needs_kind": nk,
            "has_pending_approval": has_apr,
            "human_required": human_req,
            "why": short(why_s.trim(), 320),
            "need": short(crate::ops::summary_text(&need_s), 500),
            "model": s(&t["model"]),
            "effort": s(&t["effort"]),
            "has_history": true,
            "prompt": s(&t["quote"]),
            "summary": crate::ops::summary_text(sr),
            "activity": crate::ops::summary_text(sr),
            "device": crate::domain::task_device_label(&t, nodes),
            "updated": t["updated"].as_i64().or_else(|| t["at"].as_i64()).unwrap_or_else(now),
        }));
    }

    out
}
