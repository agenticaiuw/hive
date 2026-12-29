//! Smart dependency & backlog triage discipline for `add_tasks` and `spawn_subagent`.
use super::super::Hive;
use crate::args;
use hive_protocol::{short, str_val as s};
use serde_json::Value;

const BACKLOG_TRIAGE_LIMIT: usize = 8;

fn format_footprint(writes: &[String], reads: &[String]) -> String {
    let mut parts = Vec::new();
    if !writes.is_empty() { parts.push(format!("writes=[{}]", writes.join(", "))); }
    if !reads.is_empty() { parts.push(format!("reads=[{}]", reads.join(", "))); }
    parts.join(", ")
}

fn has_serial_override(item: &Value, top: &Value) -> bool {
    !s(&item["dependency_reason"]).trim().is_empty() || !s(&top["dependency_reason"]).trim().is_empty()
        || item["force_serial"] == true || top["force_serial"] == true
}

impl Hive {
    pub(super) fn check_disjoint_depends_on(&self, title: &str, explicit_deps: &[i64], (writes, reads): (&[String], &[String]), item: &Value, top: &Value) -> Result<(), String> {
        if explicit_deps.is_empty() || (writes.is_empty() && reads.is_empty()) || has_serial_override(item, top) { return Ok(()); }
        for &dep_id in explicit_deps {
            if dep_id <= 0 || self.db.get("select status from tasks where id=?", args!(dep_id)).is_some_and(|r| s(&r["status"]) == "dropped") { continue; }
            let Some((tw, tr)) = self.task_footprint_for(dep_id) else { continue };
            let overlaps = writes.iter().any(|w| tw.iter().chain(tr.iter()).any(|o| Self::footprints_overlap(w, o)))
                || reads.iter().any(|r| tw.iter().any(|ow| Self::footprints_overlap(r, ow)));
            if !overlaps {
                return Err(format!(
                    "Disjoint-footprint `depends_on` rejected for \"{}\" -> #{dep_id}: declared footprints are completely disjoint (new: {}; #{dep_id}: {}). Remove `depends_on` so unrelated work runs in parallel, or pass `dependency_reason=\"...\"` (or `force_serial=true`) if a real ordering constraint applies.",
                    short(title.trim(), 64), format_footprint(writes, reads), format_footprint(&tw, &tr)
                ));
            }
        }
        Ok(())
    }

    pub(super) fn check_backlog_triage_gate(&self, agent: i64, parent_proj: &str, top: &Value, specs: &[Value]) -> Result<(), String> {
        if top["triage_ack"] == true || specs.iter().any(|sp| sp["triage_ack"] == true || sp["replaces"].as_i64().unwrap_or(0) > 0) { return Ok(()); }
        let (canon, title, path) = super::super::project_lead::project_aliases(self, parent_proj);
        let rows = if super::super::project_lead::is_named_project(&canon) {
            self.db.all("select id, status, title from tasks where status in ('open','queued','waiting_on') and coalesce(assignee,'agent')!='owner' and (agent_id=?1 or lower(trim(coalesce(project,'')))=lower(?2) or (?3!='' and lower(trim(coalesce(project,'')))=lower(?3)) or (?4!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?4))) order by case when status in ('queued','waiting_on') then 0 else 1 end, at asc, id asc", args!(agent, canon.as_str(), title.as_str(), path.as_str()))
        } else {
            self.db.all("select id, status, title from tasks where agent_id=? and status in ('open','queued','waiting_on') and coalesce(assignee,'agent')!='owner' order by case when status in ('queued','waiting_on') then 0 else 1 end, at asc, id asc", args!(agent))
        };
        if rows.len() < BACKLOG_TRIAGE_LIMIT { return Ok(()); }
        let oldest: Vec<String> = rows.iter().take(6).map(|r| format!("#{} [{}] \"{}\"", r["id"], s(&r["status"]), short(&s(&r["title"]), 48))).collect();
        Err(format!(
            "Backlog triage gate: {} non-owner open/queued/waiting_on tasks are already stacked in this project/session (limit {BACKLOG_TRIAGE_LIMIT}). Oldest queued/waiting items: {}. Close completed work via `end_tasks`, supersede stale items with `replaces=<id>`, or pass `triage_ack=true` after triaging.",
            rows.len(), oldest.join(", ")
        ))
    }

    pub(super) fn check_spawn_subagent_discipline(&self, task: i64, a: &Value) -> Result<(), String> {
        let explicit_deps = Self::parse_depends_on(&a["depends_on"]);
        if explicit_deps.is_empty() { return Ok(()); }
        let folder_norm = crate::db::canonical_folder(&self.task_folder(task));
        let (writes, reads) = (Self::parse_footprints(&a["writes"], &folder_norm), Self::parse_footprints(&a["reads"], &folder_norm));
        self.check_disjoint_depends_on(&s(&a["title"]), &explicit_deps, (&writes, &reads), a, a)
    }

    pub(super) fn check_add_tasks_discipline(&self, agent: i64, parent_proj: &str, folder_norm: &str, top: &Value, specs: &[Value]) -> Result<(), String> {
        self.check_backlog_triage_gate(agent, parent_proj, top, specs)?;
        for spec in specs {
            let explicit_deps = Self::parse_depends_on(&spec["depends_on"]);
            if explicit_deps.is_empty() { continue; }
            let (writes, reads) = (Self::parse_footprints(&spec["writes"], folder_norm), Self::parse_footprints(&spec["reads"], folder_norm));
            self.check_disjoint_depends_on(&s(&spec["title"]), &explicit_deps, (&writes, &reads), spec, top)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests_extra::make_test_hive;
    use crate::{args, db::now};
    use hive_protocol::str_val as s;
    use serde_json::{json, Value};

    #[test]
    fn disjoint_depends_on_and_backlog_triage_gates_enforce_parallel_discipline() {
        let (hive, ts) = (make_test_hive(), now());
        let req = hive.db.run("insert into requests(text,node,context,status,at) values('Build A, Build B, Build C, Build D, Build E, Build F','mac','{\"folder\":\"/Users/you/demo\"}','done',?)", args!(ts));
        let root = hive.add_task(req, &json!({"title":"Lead","quote":"Build A, Build B, Build C, Build D, Build E, Build F","project":"demo","nodes":["vm"],"mode":"direct"}));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Lead','working',?,?)", args!(root, ts, ts));
        hive.db.run("update tasks set agent_id=?, status='working', title_refined=1 where id=?", args!(aid, root));
        let a_res: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Build A","quote":"Build A","writes":["src/a.rs"]}), aid, root).unwrap())).unwrap();
        let tid_a = a_res["tasks"][0]["id"].as_i64().unwrap();
        // 1. Disjoint depends_on on add_tasks is rejected with exact footprints, while dependency_reason / force_serial / overlap pass.
        let err_add = hive.tool_inner("add_tasks", &json!({"title":"Build B","quote":"Build B","writes":["src/b.rs"],"depends_on":[tid_a]}), aid, root).unwrap_err();
        assert!(err_add.contains("Disjoint-footprint `depends_on` rejected") && err_add.contains("src/b.rs") && err_add.contains("src/a.rs"), "got: {err_add}");
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Build B","quote":"Build B","writes":["src/b.rs"],"depends_on":[tid_a],"dependency_reason":"Needs A API contract"}), aid, root).is_ok());
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Build C","quote":"Build C","writes":["src/c.rs"],"depends_on":[tid_a],"force_serial":true}), aid, root).is_ok());
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Build D","quote":"Build D","reads":["src/a.rs"],"depends_on":[tid_a]}), aid, root).is_ok());
        // 2. Disjoint depends_on on spawn_subagent is rejected with exact footprints, while dependency_reason / force_serial / overlap pass.
        let err_sub = hive.tool_inner("spawn_subagent", &json!({"title":"Sub B","prompt":"Edit b","provider":"codex","model":"gpt-6.1-sol","effort":"medium","writes":["src/b.rs"],"depends_on":[tid_a]}), aid, root).unwrap_err();
        assert!(err_sub.contains("Disjoint-footprint `depends_on` rejected") && err_sub.contains("src/b.rs") && err_sub.contains("src/a.rs"), "got: {err_sub}");
        assert!(hive.tool_inner("spawn_subagent", &json!({"title":"Sub B","prompt":"Edit b","provider":"codex","model":"gpt-6.1-sol","effort":"medium","writes":["src/b.rs"],"depends_on":[tid_a],"dependency_reason":"Runtime schema dependency"}), aid, root).is_ok());
        assert!(hive.tool_inner("spawn_subagent", &json!({"title":"Sub C","prompt":"Edit c","provider":"codex","model":"gpt-6.1-sol","effort":"medium","writes":["src/c.rs"],"depends_on":[tid_a],"force_serial":true}), aid, root).is_ok());
        assert!(hive.tool_inner("spawn_subagent", &json!({"title":"Sub A2","prompt":"Edit a","provider":"codex","model":"gpt-6.1-sol","effort":"medium","writes":["src/a.rs"],"depends_on":[tid_a]}), aid, root).is_ok());
        // 3. Backlog triage gate allows < 8 and rejects >= 8 non-owner open/queued/waiting_on tasks, listing oldest queued/waiting IDs; replaces & triage_ack unblock it.
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Build F","quote":"Build F"}), aid, root).is_ok());
        let mut stale_ids = Vec::new();
        for i in 0..4 {
            let st = if i < 2 { "waiting_on" } else { "queued" };
            stale_ids.push(hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo',?,'q','[\"vm\"]','normal',?,?,'checklist',?,?)", args!(req, format!("Stale {i}"), st, aid, ts - 10_000 + i, ts)));
        }
        let err_bl = hive.tool_inner("add_tasks", &json!({"title":"Build E","quote":"Build E"}), aid, root).unwrap_err();
        assert!(err_bl.contains("Backlog triage gate") && err_bl.contains(&format!("#{}", stale_ids[0])) && err_bl.contains("triage_ack=true"), "got: {err_bl}");
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Build E","quote":"Build E","replaces":stale_ids[0]}), aid, root).is_ok());
        assert!(hive.tool_inner("add_tasks", &json!({"title":"Build E2","quote":"Build E","triage_ack":true}), aid, root).is_ok());
    }
}
