//! Task-level project lead & subagent flag annotation and secondary-task checks.
use super::dedupe::{canonical_project_slug, is_healthy_external_project_task};
use super::resolve::resolve_project_lead;
use crate::domain::project::{canonical_project_slug_from_list, is_named_project};
use crate::hive::Hive;
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Annotates `/api/state` tasks so every explicit subagent AND every non-lead secondary
/// session/task in a named project carries `is_subagent = true` and
/// `parent_task_id = lead_task_id` (`effective_parent_task_id = lead_task_id`), ensuring
/// neither Mac nor Web ever renders secondary/subagent sessions as top-level rows on the
/// Agents page. Owner tasks (`assignee='owner'`) are never marked as subagents.
pub fn annotate_tasks_with_project_leads(
    tasks: &mut [Value],
    projects: &[Value],
    leads: &HashMap<String, (i64, i64)>,
) {
    for task in tasks.iter_mut() {
        if s(&task["assignee"]) == "owner" {
            task["is_subagent"] = json!(false);
            continue;
        }
        let cur_pid = task["parent_task_id"].as_i64().unwrap_or(0);
        let explicit_sub = cur_pid > 0
            || !s(&task["handoff_from"]).trim().is_empty()
            || s(&task["agent_role"]) == "subagent"
            || s(&task["mode"]) == "subagent";
        if explicit_sub {
            task["is_subagent"] = json!(true);
            let tid = task["id"].as_i64().unwrap_or(0);
            let eff = if cur_pid > 0 {
                cur_pid
            } else {
                let canon = canonical_project_slug_from_list(&s(&task["project"]), projects);
                if is_named_project(&canon) {
                    leads
                        .get(&canon.to_ascii_lowercase())
                        .map(|&(_, ltid)| ltid)
                        .filter(|&ltid| ltid > 0 && ltid != tid)
                        .unwrap_or(0)
                } else {
                    0
                }
            };
            if eff > 0 {
                task["parent_task_id"] = json!(eff);
                task["effective_parent_task_id"] = json!(eff);
            }
            continue;
        }
        if task["is_system_service"] == true {
            task["is_subagent"] = json!(false);
            continue;
        }
        let canon = canonical_project_slug_from_list(&s(&task["project"]), projects);
        if is_named_project(&canon) && !is_healthy_external_project_task(task) {
            if let Some(&(lead_aid, lead_tid)) = leads.get(&canon.to_ascii_lowercase()) {
                let aid = task["agent_id"].as_i64().unwrap_or(0);
                let tid = task["id"].as_i64().unwrap_or(0);
                let is_lead = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
                if lead_aid > 0 && lead_tid > 0 && !is_lead && tid != lead_tid {
                    task["parent_task_id"] = json!(lead_tid);
                    task["effective_parent_task_id"] = json!(lead_tid);
                    task["is_subagent"] = json!(true);
                    continue;
                }
            }
        }
        task["is_subagent"] = json!(false);
    }
}

/// Returns true when a non-owner task belongs to a named project whose canonical Lead Agent
/// is a different agent (used by Catch-Up / review queues to exclude secondary sessions).
pub fn is_secondary_project_task(hive: &Hive, task: &Value) -> bool {
    if s(&task["assignee"]) == "owner" || is_healthy_external_project_task(task) {
        return false;
    }
    let proj = s(&task["project"]);
    let canon = canonical_project_slug(hive, &proj);
    if !is_named_project(&canon) {
        return false;
    }
    let Some((lead_aid, lead_tid)) = resolve_project_lead(hive, &canon) else {
        return false;
    };
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let tid = task["id"].as_i64().unwrap_or(0);
    let is_lead = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
    !is_lead && tid != lead_tid
}
