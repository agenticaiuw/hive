use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    pub fn parse_depends_on(v: &Value) -> Vec<i64> {
        crate::domain::parse_depends_on(v)
    }

    pub(crate) fn task_deps(&self, row: &Value) -> Vec<i64> {
        let mut deps = Self::parse_depends_on(&row["depends_on"]);
        for n in Self::parse_depends_on(&row["depends_on_json"]) {
            if n > 0 && !deps.contains(&n) { deps.push(n); }
        }
        deps
    }

    pub(crate) fn unresolved_deps(&self, deps: &[i64]) -> Vec<i64> {
        deps.iter().copied().filter(|&d| {
            self.db.get("select status from tasks where id=?", args!(d)).map(|r| s(&r["status"])).unwrap_or_default() != "done"
        }).collect()
    }

    pub(crate) fn dep_wait_label(&self, blocked_by: &[i64], task_project: &str) -> Option<String> {
        if blocked_by.is_empty() { return None; }
        let titles: Vec<String> = blocked_by.iter().filter_map(|&d| {
            self.db.get("select title, coalesce(project,'') as project from tasks where id=?", args!(d)).and_then(|r| {
                let title = short(s(&r["title"]).trim(), 48);
                if title.is_empty() { return None; }
                let dp = s(&r["project"]).trim().to_string();
                if !dp.is_empty() && (task_project.trim().is_empty() || !dp.eq_ignore_ascii_case(task_project.trim())) {
                    Some(format!("[{}] {title}", short(&dp, 24)))
                } else {
                    Some(title)
                }
            })
        }).collect();
        if titles.is_empty() { return Some("Waiting on prerequisite task".into()); }
        Some(if titles.len() == 1 { format!("Waiting on {}", titles[0]) } else { format!("Waiting on {} (+{} more)", titles[0], titles.len() - 1) })
    }

    pub(crate) fn has_dep_cycle(&self, task_id: i64, candidate_deps: &[i64]) -> bool {
        if task_id <= 0 {
            return false;
        }
        let targets = self.raw_assigned_target_tasks(task_id);
        let (mut seen, mut stack) = (std::collections::HashSet::new(), candidate_deps.to_vec());
        while let Some(cur) = stack.pop() {
            if cur == task_id || targets.contains(&cur) {
                return true;
            }
            if cur <= 0 || !seen.insert(cur) {
                continue;
            }
            if let Some(row) = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(cur)) {
                stack.extend(self.task_deps(&row));
            }
        }
        false
    }

    pub fn update_task_depends_on(&self, task_id: i64, depends_on: &Value) -> Result<Vec<i64>, String> {
        self.update_task_depends_on_inner(task_id, depends_on, false)
    }

    pub(crate) fn update_task_depends_on_inner(&self, task_id: i64, depends_on: &Value, allow_working_subagent: bool) -> Result<Vec<i64>, String> {
        let Some(row) = self.db.get("select status, coalesce(agent_id,0) as aid from tasks where id=?", args!(task_id)) else {
            return Err(format!("No task #{task_id}."));
        };
        let deps = Self::parse_depends_on(depends_on);
        if !deps.is_empty() {
            let (st, aid) = (s(&row["status"]), row["aid"].as_i64().unwrap_or(0));
            if self.is_subagent_task(aid, task_id) && (matches!(st.as_str(), "done" | "dropped") || (!allow_working_subagent && st == "working")) {
                return Err(format!("Cannot wire dependencies onto {st} subagent #{task_id}."));
            }
            if deps.iter().any(|d| self.raw_assigned_target_tasks(task_id).contains(d)) {
                return Err(format!("Subagent #{task_id} cannot depend on its own target task."));
            }
        }
        if self.has_dep_cycle(task_id, &deps) {
            return Err(format!("Dependency cycle rejected for task #{task_id}."));
        }
        let (dep, dep_json, has_unmet) = (deps.first().copied().unwrap_or(0), if deps.is_empty() { String::new() } else { json!(deps).to_string() }, i64::from(!self.unresolved_deps(&deps).is_empty()));
        self.db.run("update tasks set depends_on=?, depends_on_json=?, status=case when ?=1 and status in ('working','open','idle') then 'waiting_on' else status end, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(dep, dep_json, has_unmet, now(), task_id));
        self.bump();
        Ok(deps)
    }

    pub fn normalize_assignee(v: &Value) -> &'static str { match v.as_str().unwrap_or("").trim().to_ascii_lowercase().as_str() { "owner" | "human" => "owner", _ => "agent" } }
}
