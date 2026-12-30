use super::worker_cmd::WorkerCmdSpec;
use super::WORKER_TASK_GROUNDING_NOTE;
use crate::{args, db::now, hive::{names, Engine, Hive, MCP_NOTES}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::io::Write;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

impl Hive {
    pub(in crate::hive) fn spawn_turn(self: &Arc<Self>, agent: i64, text: String) {
        if self.is_external_agent(agent) {
            return;
        }
        if !["Message from owner", "[URGENT LIVE OWNER MESSAGE", "Start on your task", "Hive restarted", "Model/provider switched", "Resumed on "].iter().any(|p| text.starts_with(p)) {
            let tid = self.db.get("select task_id from agents where id=?", args!(agent)).and_then(|r| r["task_id"].as_i64()).unwrap_or(0);
            if tid > 0 { if let Err(reason) = self.check_spin_breaker(tid) { self.trip_spin_breaker(agent, tid, &reason); return; } }
        }
        if self.is_stub() {
            let tid = self.db.get("select task_id from agents where id=?", args!(agent)).and_then(|r| r["task_id"].as_i64()).unwrap_or(0);
            self.log(agent, tid, 0, "model input", &text);
            return;
        }
        // Reserve the agent's running slot synchronously before spawning the launch thread so rapid
        // back-to-back launches (e.g. grant + message) cannot race and spawn duplicate child processes.
        let slot: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
        let prev = self.running.lock().unwrap().insert(agent, slot.clone());
        let me = self.clone();
        std::thread::spawn(move || {
            if let Some(old_slot) = prev {
                if let Some(mut child) = old_slot.lock().unwrap().take() {
                    hive_protocol::process::kill_process_tree(&mut child, Duration::from_millis(300));
                }
            }
            if let Err(e) = me.run_worker_turn(agent, &text, slot.clone()) {
                let still_current = {
                    let mut running = me.running.lock().unwrap();
                    if running.get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) {
                        running.remove(&agent);
                        true
                    } else {
                        false
                    }
                };
                if !still_current {
                    return;
                }
                let tid = me
                    .db
                    .get("select task_id from agents where id=?", args!(agent))
                    .and_then(|r| r["task_id"].as_i64())
                    .unwrap_or(0);
                let (ts, why, need) = (now(), format!("Hive couldn't run worker: {e}"), "Send a message to retry.");
                me.db.run(
                    "update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status not in ('done','dropped')",
                    args!(why.clone(), need, format!("[needs] {}", short(&why, 220)), ts, tid),
                );
                me.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
                me.close_agent_tabs(tid, "worker_crash");
                me.close_agent_tabs_for_agent(agent, "worker_crash", false);
                me.demote_assigned_target_tasks(tid, ts);
                if me.is_subagent_task(agent, tid) { me.notify_parent_subagent_paused(tid, "error", &why, need); }
                me.log(agent, tid, 0, "hive", &format!("Couldn't run the worker: {e}"));
                me.bump();
            }
        });
    }

    fn run_worker_turn(self: &Arc<Self>, agent: i64, text: &str, slot: Arc<Mutex<Option<std::process::Child>>>) -> Result<(), String> {
        let still_active = || self.running.lock().unwrap().get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot));
        if !still_active() || self.is_external_agent(agent) {
            return Ok(());
        }
        let epoch = self.runner_epoch(agent);
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            return Ok(());
        }
        let task = self.db.get("select * from tasks where id=?", args!(a["task_id"].clone())).ok_or("no such task")?;
        let tid = task["id"].as_i64().unwrap_or(0);
        self.with_evidence_mut(agent, |ev| {
            ev.turn_started_at = now();
            ev.created_approvals.clear();
        });
        let eng = self.resolve_engine(&s(&task["provider"]))?;
        let (cwd, token) = (self.cwd(&task), crate::util::random(24));
        if let Ok(o) = Command::new("git").args(["-C", &cwd.to_string_lossy(), "rev-parse", "HEAD"]).output() {
            if o.status.success() {
                let sha = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !sha.is_empty() {
                    self.with_evidence_mut(agent, |ev| {
                        if ev.base_head.is_none() { ev.base_head = Some(sha.clone()); }
                        if ev.protected_baseline.is_none() {
                            let base_ref = ev.base_head.as_deref().unwrap_or(&sha);
                            ev.protected_baseline = Some(Self::snapshot_protected_files(&cwd, base_ref));
                            ev.had_baseline_diff = !hive_rules::diff_files_from(&cwd.to_string_lossy(), base_ref).is_empty();
                        }
                    });
                }
            }
        }
        let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
        let want_tools = names(&self.tools_for(&self.task_kinds(&task)));
        let thread = s(&a["thread"]);
        let thread_tok = (!thread.is_empty()).then(|| serde_json::from_str::<Value>(&s(&a["usage"])).ok().and_then(|u| u[&thread]["total"].as_i64()).unwrap_or(0)).unwrap_or(0);
        let rollover = matches!(eng, Engine::Antigravity { .. }) && thread_tok > 700_000;
        let fresh = thread.is_empty() || rollover || s(&a["tools"]) != want_tools;
        if rollover {
            self.db.run("update agents set thread=NULL where id=?", args!(agent));
            self.log(agent, tid, 0, "hive", &format!("Context reached {}k tokens — rolling over cleanly to a fresh thread.", thread_tok / 1000));
        }
        let sys = if !fresh {
            self.db
                .get("select text from log where agent_id=? and task_id=? and who='session input' order by id desc limit 1", args!(agent, tid))
                .map(|r| s(&r["text"]))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("{}\n\n{WORKER_TASK_GROUNDING_NOTE}\n\n{MCP_NOTES}", self.instructions(&task)))
        } else {
            let s_txt = format!("{}\n\n{WORKER_TASK_GROUNDING_NOTE}\n\n{MCP_NOTES}", self.instructions(&task));
            if self.db.get("select text from log where agent_id=? and task_id=? and who='session input' order by id desc limit 1", args!(agent, tid)).is_none_or(|r| s(&r["text"]) != s_txt) {
                self.log(agent, tid, 0, "session input", &s_txt);
            }
            s_txt
        };
        let turn_text = if !fresh {
            self.with_followup_rules(&task, &sys, text)
        } else {
            let hf_block = self.collect_pending_handoffs_for_fresh_turn(agent, tid, rollover);
            if hf_block.is_empty() { text.to_string() } else { format!("{hf_block}\n\n{text}") }
        };
        if !self.is_stub() && agent > 0 && tid > 0 {
            let req = self.db.get("select context, text from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
            let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
            let is_subagent = s(&a["role"]) == "subagent" || self.is_subagent_session(agent, &task, &ctx);
            let is_bg = crate::hive::gates::is_bg_service_task(&task, &ctx);
            if !is_subagent && !is_bg {
                if let Some(preview) = self.resolve_needs_add_task_prompt(agent, &task, &req, &ctx, fresh && !rollover, text) {
                    self.with_evidence_mut(agent, |ev| ev.needs_add_task = Some(preview));
                }
            }
        }
        if !still_active() || self.runner_epoch(agent) != epoch { return Ok(()); }
        self.log(agent, tid, 0, "model input", text);
        let family = crate::hive::model_family(&eng, &model);
        {
            let running = self.running.lock().unwrap();
            if !running.get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) || self.runner_epoch(agent) != epoch { return Ok(()); }
            self.db.run("update agents set tools=?, model=?, effort=?, status='working', updated=? where id=?", args!(want_tools, family, effort, now(), agent));
        }
        self.bump();
        {
            let mut mcp = self.mcp.lock().unwrap();
            if mcp.len() > 256 { mcp.retain(|_, (a, ep)| *a == 0 || *ep == self.runner_epoch(*a)); }
            mcp.insert(token.clone(), (agent, epoch));
        }
        let mcp_url = format!("{}/mcp/{token}", self.local);
        let (mut cmd, prompt, mut agy_lease) = self.build_worker_turn_cmd(WorkerCmdSpec {
            eng: &eng, cwd: &cwd, agent, token: &token, mcp_url: &mcp_url, model: &model, effort: &effort,
            thread: &thread, sys: &sys, turn_text, fresh, rollover,
        })?;
        let cleanup = |tok: &str, al: &mut Option<crate::hive::warm_pool::AgyHomeLease>| {
            self.mcp.lock().unwrap().remove(tok);
            let _ = al.take();
        };
        if !still_active() || self.runner_epoch(agent) != epoch { cleanup(&token, &mut agy_lease); return Ok(()); }
        hive_protocol::process::configure_process_group(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| { cleanup(&token, &mut agy_lease); format!("couldn't start {}: {e}", Self::engine_id(&eng)) })?;
        let (stdin_opt, stdout, stderr_opt) = (child.stdin.take(), child.stdout.take().unwrap(), child.stderr.take());
        let orphan = {
            let running = self.running.lock().unwrap();
            if running.get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) { *slot.lock().unwrap() = Some(child); None } else { Some(child) }
        };
        if let Some(mut orphan) = orphan {
            hive_protocol::process::kill_process_tree(&mut orphan, Duration::from_millis(300));
            cleanup(&token, &mut agy_lease);
            return Ok(());
        }
        if let Some(mut stdin) = stdin_opt {
            if !prompt.is_empty() { std::thread::spawn(move || { stdin.write_all(prompt.as_bytes()).ok(); }); }
        }
        let stderr_join = stderr_opt.map(|err| {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = Vec::new();
                err.take(4096).read_to_end(&mut buf).ok();
                String::from_utf8_lossy(&buf).trim().to_string()
            })
        });
        let (err_msg, raw_out) = self.consume_worker_stdout(agent, tid, epoch, &cwd, stdout);
        let (interrupted, running_empty) = {
            let mut running = self.running.lock().unwrap();
            let int = if running.get(&agent).is_some_and(|current| Arc::ptr_eq(current, &slot)) { running.remove(&agent); false } else { true };
            (int, running.is_empty())
        };
        if running_empty && !self.is_stub() && self.pending_restart.load(std::sync::atomic::Ordering::SeqCst) { self.restart_after_turn(); }
        let exit_ok = slot.lock().unwrap().take().and_then(|mut c| c.wait().ok()).is_none_or(|st| st.success());
        let stderr_tail = stderr_join.and_then(|h| h.join().ok()).unwrap_or_default();
        self.mcp.lock().unwrap().remove(&token);
        let _ = agy_lease.take();
        let superseded = interrupted || self.runner_epoch(agent) != epoch;
        if !superseded { self.release_all(agent); }
        let turn_err = err_msg.or_else(|| {
            (!superseded && !exit_ok).then(|| {
                if !stderr_tail.is_empty() { short(&stderr_tail, 600) } else if !raw_out.is_empty() { raw_out } else { "Agent process exited with a non-zero status".into() }
            })
        });
        if !superseded {
            if let Some(e) = &turn_err { if !e.trim().eq_ignore_ascii_case("interrupted") { self.log(agent, tid, 0, "hive", &format!("Turn failed: {e}")); } }
        }
        let eff_status = if superseded || turn_err.as_deref().is_some_and(|e| e.trim().eq_ignore_ascii_case("interrupted")) { "interrupted" } else { "completed" };
        self.after_turn(agent, tid, eff_status, turn_err.as_deref());
        Ok(())
    }
}
