//! Local and remote workspace git checkpoint guards and `needs` status transitions.
use super::super::Hive;
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

impl Hive {
    pub(super) fn check_local_workspace_checkpoint(&self, agent: i64, task: i64, cwd: &Path, edited_in_turn: bool, is_subagent: bool, is_external: bool) -> Option<(&'static str, String)> {
        let dir_s = cwd.to_string_lossy();
        let touched: Vec<String> = if !is_subagent && !is_external { self.current_evidence(agent).edited_files.into_iter().collect() } else { Vec::new() };
        let edited_in_repo = if touched.is_empty() { edited_in_turn } else { edited_in_turn && touched.iter().any(|p| hive_protocol::rules::repo_relative_path(&dir_s, p).is_some()) };
        let health = (!is_subagent && !is_external).then(|| hive_protocol::rules::inspect_repo_checkpoint_health(cwd)).flatten()
            .map(|h| if touched.is_empty() { h } else { hive_protocol::rules::filter_checkpoint_health_for_agent(&dir_s, &h, &touched, false) });
        if touched.is_empty() || health.as_ref().is_some_and(|h| h.dirty_files > 0) {
            if let Some((tag, mut msg)) = self.check_dirty_commit_guard(agent, task, cwd, edited_in_repo, is_subagent, is_external) {
                if let Some((_, extra)) = health.as_ref().and_then(|h| hive_protocol::rules::format_repo_checkpoint_notice(&dir_s, h, None, true)) { msg = format!("{msg} {extra}"); }
                return Some((tag, msg));
            }
        }
        if !edited_in_repo { return None; }
        let (need_commit, notice) = hive_protocol::rules::format_repo_checkpoint_notice(&dir_s, &health?, None, false)?;
        let since = now().saturating_sub(600_000);
        if !need_commit {
            if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text like 'unpushed commits%' and at>=?3 limit 1", args!(agent, task, since)).is_none() { self.log(agent, task, 0, "hint", &format!("unpushed commits: {notice}")); }
            return None;
        }
        if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text='dirty workspace commit' and at>=?3 limit 1", args!(agent, task, since)).is_some() { return None; }
        self.log(agent, task, 0, "hint", "dirty workspace commit");
        Some(("dirty workspace commit", notice))
    }

    fn remote_mac_uncommitted_target(&self, agent: i64, task: i64, ctx: &Value) -> Option<(String, usize, Vec<String>, bool)> {
        let ev = self.current_evidence(agent);
        let fb = { let f = s(&ctx["folder"]); if !f.trim().is_empty() { f } else { self.task_folder(task) } };
        let is_rem = |p: &str| !p.trim().is_empty() && !Path::new(p.trim()).is_dir() && (p.trim().starts_with("/Users/") || p.trim().starts_with("~/") || s(&ctx["edit_on_device"]).eq_ignore_ascii_case("mac"));
        let (mut last_ed, mut last_cm, mut cnt, mut tgt, mut touched, mut shell_mut) = (0i64, 0i64, 0usize, String::new(), Vec::<String>::new(), false);
        let since = if ev.turn_started_at > 0 { ev.turn_started_at.saturating_sub(1_000) } else { now().saturating_sub(3_600_000) };
        for r in self.db.all("select id, text from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='tool-item' and at>=?3 and (text like '%mac_put_file%' or text like '%mac_shell%') order by id asc", args!(agent, task, since)) {
            let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            if s(&v["status"]) != "completed" { continue; }
            let (id, tool) = (r["id"].as_i64().unwrap_or(0), s(&v["tool"]));
            if tool == "mac_put_file" {
                let p = s(&v["arguments"]["path"]);
                if let Some(d) = hive_protocol::rules::extract_remote_repo_folder(&p, &fb) {
                    if !tgt.is_empty() && tgt != d { touched.clear(); shell_mut = false; }
                    last_ed = id; cnt += 1; tgt = d;
                    if !p.trim().is_empty() && !touched.contains(&p) { touched.push(p); }
                }
            } else if tool == "mac_shell" {
                let cmd = s(&v["arguments"]["command"]);
                if let Some((cdir, _)) = hive_protocol::rules::git_commit_target(&cmd, &fb) {
                    if tgt.is_empty() || hive_protocol::rules::repo_relative_path(&tgt, &cdir).as_deref() == Some("") { last_cm = id; touched.clear(); shell_mut = false; }
                } else if hive_protocol::rules::is_remote_shell_mutating(&cmd) {
                    if let Some(d) = hive_protocol::rules::extract_remote_repo_folder(&cmd, &fb) {
                        if !tgt.is_empty() && tgt != d { touched.clear(); }
                        last_ed = id; cnt += 1; shell_mut = true;
                        for p in hive_protocol::rules::extract_remote_shell_touched_paths(&cmd, &d) { if !touched.contains(&p) { touched.push(p); } }
                        tgt = d;
                    }
                }
            }
        }
        if cnt > 0 && last_cm < last_ed && !tgt.trim().is_empty() { return Some((tgt, cnt, touched, shell_mut)); }
        if cnt == 0 && last_cm == 0 && is_rem(&fb) {
            let matched: Vec<String> = ev.edited_files.iter().filter(|p| hive_protocol::rules::repo_relative_path(&fb, p).is_some()).cloned().collect();
            if !matched.is_empty() { return Some((fb.clone(), matched.len(), matched.clone(), matched.iter().any(|p| hive_protocol::rules::repo_relative_path(&fb, p).as_deref() == Some("")))); }
        }
        None
    }

    pub(super) fn check_remote_mac_commit_checkpoint(&self, agent: i64, task: i64, ctx: &Value) -> Option<(&'static str, String)> {
        let (folder, edits, touched, shell_mut) = self.remote_mac_uncommitted_target(agent, task, ctx)?;
        let since = now().saturating_sub(600_000);
        if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text='remote workspace commit' and at>=?3 limit 1", args!(agent, task, since)).is_some() { return None; }
        let probe_raw = (!self.is_stub()).then(|| self.db.all("select id, kind, coalesce(display_name,name) as name, seen from nodes where kind='mac' order by seen desc", &[]).into_iter().find(super::super::node_online))
            .flatten().and_then(|mac| self.call_node(&mac, "mac_shell", &json!({"command": hive_protocol::rules::remote_repo_probe_command(&folder), "timeout": 8}), agent, 10).ok())
            .map(|o| if o.is_string() { s(&o) } else { s(&o["text"]) });
        if probe_raw.as_deref().is_some_and(|t| t.lines().any(|l| l.trim() == "HIVE_NOT_GIT")) { return None; }
        let msg = if let Some(h) = probe_raw.as_deref().and_then(hive_protocol::rules::parse_remote_repo_probe) {
            let scoped = hive_protocol::rules::filter_checkpoint_health_for_agent(&folder, &h, &touched, shell_mut);
            let (need_c, notice) = hive_protocol::rules::format_repo_checkpoint_notice(&folder, &scoped, Some("mac"), true)?;
            if !need_c { self.log(agent, task, 0, "hint", &format!("unpushed commits: {notice}")); return None; }
            notice
        } else { hive_protocol::rules::format_remote_checkpoint_fallback(&folder, "mac", edits) };
        self.log(agent, task, 0, "hint", "remote workspace commit");
        Some(("remote workspace commit", msg))
    }

    pub(in crate::hive) fn attach_checkpoint_reminder(&self, agent: i64, tid: i64, entry: &mut Value) {
        let ctx: Value = self.db.get("select request_id from tasks where id=?", args!(tid)).and_then(|r| self.db.get("select context from requests where id=?", args!(r["request_id"].clone()))).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        let (mut notes, existing) = (Vec::new(), s(&entry["commit_reminder"]));
        if !self.is_subagent_task(agent, tid) {
            let f = self.task_folder(tid);
            let ws = if !f.trim().is_empty() && Path::new(f.trim()).is_dir() { Some(std::path::PathBuf::from(f.trim())) } else { self.db.get("select id, project, nodes from tasks where id=?", args!(tid)).map(|r| self.cwd(&r)).filter(|d| d.is_dir()) };
            if let Some(dir) = ws { if let Some((_, n)) = hive_protocol::rules::inspect_repo_checkpoint_health(&dir).and_then(|h| hive_protocol::rules::format_repo_checkpoint_notice(&dir.to_string_lossy(), &h, None, !existing.is_empty())) { notes.push(n); } }
        }
        if let Some((rf, ed, _, _)) = self.remote_mac_uncommitted_target(agent, tid, &ctx) { notes.push(hive_protocol::rules::format_remote_checkpoint_fallback(&rf, "mac", ed)); }
        if !notes.is_empty() { entry["commit_reminder"] = json!(if existing.is_empty() { notes.join(" ") } else { format!("{existing} {}", notes.join(" ")) }); }
    }

    pub(super) fn mark_needs(self: &Arc<Self>, agent: i64, task: i64, why: &str, need: &str) { self.mark_needs_with_kind(agent, task, true, "error", "mark_needs", why, need); }
    pub(in crate::hive) fn mark_needs_gate(self: &Arc<Self>, agent: i64, task: i64, why: &str, need: &str) { self.mark_needs_with_kind(agent, task, false, "harness", "mark_needs_gate", why, need); }
    pub(super) fn mark_needs_with_kind(self: &Arc<Self>, agent: i64, task: i64, is_err: bool, kind: &str, tab_reason: &str, why: &str, need: &str) {
        self.db.run("update tasks set status='needs', needs_is_error=?, needs_kind=?, resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'", args!(i64::from(is_err), kind, why, need, format!("[needs] {}", short(why, 220)), now(), task));
        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
        self.close_agent_tabs(task, tab_reason);
        self.notify_parent_subagent_paused(task, kind, why, need);
    }
}
