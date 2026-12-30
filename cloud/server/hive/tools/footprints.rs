//! Footprint parsing/persistence, task folder resolution, clarification options, and target-task resolution.
use super::super::Hive;
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    fn normalize_footprint(raw: &str, folder_norm: &str) -> String {
        let t = raw.trim();
        if t.is_empty() { return String::new(); }
        if t == "." || t == "./" { return ".".into(); }
        let mut n = hive_protocol::normalize_rel_path(t).to_ascii_lowercase();
        let fn_low = hive_protocol::normalize_rel_path(folder_norm).to_ascii_lowercase();
        if !fn_low.is_empty() {
            if n == fn_low { return ".".into(); }
            if let Some(rest) = n.strip_prefix(&format!("{fn_low}/")) { n = rest.to_string(); }
        }
        n.trim_start_matches("./").trim_end_matches('/').to_string()
    }

    pub(in crate::hive) fn parse_footprints(v: &Value, folder_norm: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |raw: &str| {
            let n = Self::normalize_footprint(raw, folder_norm);
            if !n.is_empty() && !out.contains(&n) { out.push(n); }
        };
        if let Some(arr) = v.as_array() {
            for x in arr { if let Some(raw) = x.as_str() { push(raw); } }
        } else if let Some(raw) = v.as_str() {
            push(raw);
        }
        out
    }

    pub(crate) fn footprints_overlap(a: &str, b: &str) -> bool {
        hive_protocol::rules::verifiers::footprints_overlap(a, b)
    }

    pub(crate) fn is_global_resource_footprint(tok: &str) -> bool {
        let t = tok.trim().to_ascii_lowercase();
        let Some((prefix, rest)) = t.split_once(':') else { return false };
        let rest = rest.trim();
        if prefix.len() < 2 || rest.is_empty() || matches!(rest, "." | "..") || rest.starts_with('/') || rest.starts_with('\\') {
            return false;
        }
        matches!(
            prefix,
            "gpu" | "compute" | "resource" | "quota" | "provider" | "device" | "account" | "deploy" | "env" | "service" | "lock"
                | "colab" | "phone" | "mac" | "vm" | "browser"
        )
    }

    pub(in crate::hive) fn footprints_same_scope(&self, project: &str, folder_norm: &str, row_proj: &str, row_folder: &str) -> bool {
        let (pa, pb) = (super::super::project_lead::canonical_project_slug(self, project), super::super::project_lead::canonical_project_slug(self, row_proj));
        let (na, nb) = (super::super::project_lead::is_named_project(&pa), super::super::project_lead::is_named_project(&pb));
        if na && nb && !pa.eq_ignore_ascii_case(&pb) { return false; }
        let (fa, fb) = (crate::db::canonical_folder(folder_norm), crate::db::canonical_folder(row_folder));
        let (fa_r, fb_r) = (hive_protocol::normalize_rel_path(&fa).to_ascii_lowercase(), hive_protocol::normalize_rel_path(&fb).to_ascii_lowercase());
        if !fa_r.is_empty() && !fb_r.is_empty() {
            if hive_protocol::is_ephemeral_workspace_dir(&fa) || hive_protocol::is_ephemeral_workspace_dir(&fb) {
                return fa_r == fb_r && na == nb;
            }
            return crate::db::folder_matches(&fa, &fb) || crate::db::folder_matches(&fa_r, &fb_r);
        }
        na && nb && pa.eq_ignore_ascii_case(&pb)
    }

    #[cfg(test)]
    pub(in crate::hive) fn save_task_footprint(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String])) {
        self.save_task_footprint_with_auto((tid, agent, ts), (project, folder_norm), (writes, reads), &[]);
    }

    pub(in crate::hive) fn save_task_footprint_with_auto(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String]), auto_deps: &[i64]) {
        self.save_task_footprint_with_meta((tid, agent, ts), (project, folder_norm), (writes, reads), auto_deps, "", "", false);
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::hive) fn save_task_footprint_with_meta(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String]), auto_deps: &[i64], mode: &str, verify_cmd: &str, always_save: bool) {
        if tid <= 0 || (!always_save && writes.is_empty() && reads.is_empty() && auto_deps.is_empty()) { return; }
        let scope = format!("task_footprint:{tid}");
        let mut payload = json!({"task_id": tid, "agent_id": agent, "project": project, "folder": folder_norm, "writes": writes, "reads": reads, "auto_deps": auto_deps});
        if !mode.trim().is_empty() { payload["mode"] = json!(mode.trim()); }
        if !verify_cmd.trim().is_empty() { payload["verify_cmd"] = json!(verify_cmd.trim()); }
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(scope.clone()));
        self.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('hive_config', ?, 'open', ?, ?, ?, ?)", args!(scope, format!("Footprint #{tid}"), payload.to_string(), ts, ts));
    }

    pub(crate) fn task_folder(&self, task: i64) -> String {
        if task <= 0 { return String::new(); }
        let row = self.db.get("select nodes, request_id from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let ctx: Value = self.db.get("select context from requests where id=?", args!(row["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        let f = s(&ctx["folder"]);
        if !f.is_empty() { f } else if self.task_kinds(&row).iter().any(|n| n == "hive") { self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() }
    }

    fn normalize_options(raw: &Value, max: usize, err: &str, auto_rec: bool) -> Result<Vec<Value>, String> {
        let arr = raw.as_array().filter(|v| !v.is_empty() && v.len() <= max).ok_or(err)?;
        let mut out = Vec::with_capacity(arr.len());
        for o in arr {
            let lbl = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if lbl.is_empty() { return Err(err.into()); }
            let (det, tr) = (s(&o["detail"]).trim().to_string(), s(&o["tradeoff"]).trim().to_string());
            let detail = if det.is_empty() { tr } else if tr.is_empty() { det } else { format!("{det} — {tr}") };
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, &detail) {
                return Err(err);
            }
            out.push(json!({"label": short(lbl, 180), "detail": short(&detail, hive_protocol::rules::copy_verifiers::MAX_OPTION_DETAIL_CHARS), "recommended": o["recommended"] == true, "preference_key": s(&o["preference_key"]).trim(), "preference_value": s(&o["preference_value"]).trim()}));
        }
        if auto_rec && !out.iter().any(|o| o["recommended"] == true) { out[0]["recommended"] = json!(true); }
        Ok(out)
    }

    pub(crate) fn normalize_ask_options(raw: &Value) -> Result<Vec<Value>, String> {
        Self::normalize_options(raw, 4, "Give 1-4 concrete `options` with non-empty `label`.", false)
    }

    pub(crate) fn normalize_pause_options(raw: &Value) -> Result<Vec<Value>, String> {
        Self::normalize_options(raw, 5, "When pausing a task for owner approval or input (done=false without depends_on), provide 1-4 clickable options (one recommended: true) and put the full proposal/plan/details in outcome so the owner sees both complete context and clickable choices.", true)
    }

    pub(in crate::hive) fn resolve_clarify_target_task(&self, agent: i64, default_tid: i64, explicit_tid: i64) -> Result<i64, String> {
        if explicit_tid > 0 {
            let Some(row) = self.db.get("select id, coalesce(agent_id,0) as agent_id, status from tasks where id=?", args!(explicit_tid)) else {
                return Err(format!("No such task #{explicit_tid}."));
            };
            if s(&row["status"]) == "dropped" {
                return Err(format!("Task #{explicit_tid} was dropped; pass an active task ID or create a new task via `add_tasks`."));
            }
            if agent > 0 && row["agent_id"].as_i64().unwrap_or(0) != agent {
                return Err(format!("Task #{explicit_tid} does not belong to this session; pass one of this session's task IDs."));
            }
            return Ok(explicit_tid);
        }
        if agent > 0 {
            let open_ck = self.db.all("select id, title from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued') order by id desc", args!(agent));
            if open_ck.len() >= 2 {
                let list = open_ck.iter().take(6).map(|r| format!("#{} ({})", r["id"], short(&s(&r["title"]), 56))).collect::<Vec<_>>().join(", ");
                return Err(format!("Ambiguous target task: this session has {} open checklist tasks ({list}). Pass `task=<id>` explicitly on `ask_owner`/`end_turn` (or pause the exact task via `end_tasks(task=<id>, done=false, why=..., need=..., options=...)`) so your question attaches to the right task.", open_ck.len()));
            }
            if open_ck.len() == 1 { return Ok(open_ck[0]["id"].as_i64().unwrap_or(default_tid)); }
        }
        if default_tid > 0 {
            if let Some(row) = self.db.get("select status, coalesce(mode,'worker') as mode from tasks where id=?", args!(default_tid)) {
                if s(&row["mode"]) == "checklist" && s(&row["status"]) == "done" {
                    return Err(format!("Cannot attach a clarifying question to already-completed checklist task #{default_tid} without an explicit `task=<id>`. Pass `task=<id>` explicitly or create a new task via `add_tasks` first."));
                }
            }
            return Ok(default_tid);
        }
        Err("ask_owner requires an active task.".into())
    }

    pub(in crate::hive) fn recently_paused_checklist_in_turn(&self, agent: i64) -> Option<i64> {
        if agent <= 0 { return None; }
        let started = self.current_evidence(agent).turn_started_at;
        let since = if started > 0 { started.saturating_sub(1_000) } else { now().saturating_sub(120_000) };
        self.db.get("select id from tasks where agent_id=? and mode='checklist' and status='needs' and updated>=? order by updated desc, id desc limit 1", args!(agent, since))
            .and_then(|r| r["id"].as_i64()).filter(|&id| id > 0)
    }
}
