use super::stream::{enrich_live_files_log, Ev, StreamParser};
use crate::{args, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::ChildStdout;

impl Hive {
    pub(super) fn consume_worker_stdout(
        &self,
        agent: i64,
        tid: i64,
        epoch: u64,
        cwd: &Path,
        stdout: ChildStdout,
    ) -> (Option<String>, String) {
        let mut parser = StreamParser::default();
        let mut err_msg: Option<String> = None;
        let mut raw_out = String::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                let t = line.trim();
                if !t.is_empty() && !t.starts_with("Warning:") {
                    raw_out = short(t, 400);
                }
                continue;
            };
            for ev in parser.parse(&v) {
                if self.runner_epoch(agent) != epoch {
                    continue;
                }
                match ev {
                    Ev::Session(sid) => {
                        if !self.is_external_agent(agent) {
                            self.db.run("update agents set thread=? where id=?", args!(sid, agent));
                        }
                    }
                    Ev::Usage(sid, u) => self.db.save_usage(&sid, agent, &u),
                    Ev::Text(t) => {
                        let (clean, end_json) = crate::hive::split_trailing_end_turn(&t);
                        if let Some(j) = end_json {
                            let mut last = self.last.lock().unwrap();
                            let merged = merge_end_turn(last.get(&agent).map(String::as_str), &j);
                            last.insert(agent, merged);
                        }
                        if !clean.is_empty() {
                            let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(tid)).map(|r| s(&r["text"])).unwrap_or_default();
                            if prev.trim() != clean { self.log(agent, tid, 0, "agent", clean); }
                        }
                    }
                    Ev::Command { text, failed } => {
                        let cmd_line = text.lines().next().unwrap_or("").trim_start_matches("$ ");
                        self.record_evidence_for_epoch(agent, epoch, false, cmd_line, failed.then(|| short(&text, 200)));
                        if !text.is_empty() {
                            self.log(agent, tid, 0, "command", &text);
                        }
                    }
                    Ev::Log(who, mut t) => {
                        if who == "files" {
                            self.record_evidence_for_epoch(agent, epoch, true, &t, None);
                            t = enrich_live_files_log(cwd, t);
                        } else if who == "tool-item" && ["\"run_command\"", "\"exec_command\"", "\"mac_shell\"", "\"vm_shell\"", "\"windows_shell\""].iter().any(|k| t.contains(k)) {
                            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                                let (tool, st) = (s(&v["tool"]), s(&v["status"]));
                                if matches!(tool.as_str(), "run_command" | "exec_command" | "mac_shell" | "vm_shell" | "windows_shell") && st != "inProgress" {
                                    let cmd_line = ["command", "cmd", "CommandLine"].iter().map(|k| s(&v["arguments"][*k])).find(|x| !x.is_empty()).unwrap_or_default();
                                    if !cmd_line.is_empty() {
                                        let err = (st == "failed").then(|| short(&format!("$ {cmd_line}\n{}", s(&v["output"])), 200));
                                        self.record_evidence_for_epoch(agent, epoch, false, cmd_line.lines().next().unwrap_or(&cmd_line), err);
                                    }
                                }
                            }
                        }
                        if !t.is_empty() {
                            self.log(agent, tid, 0, who, &t);
                        }
                    }
                    Ev::Error(e) => err_msg = Some(e),
                }
            }
        }
        (err_msg, raw_out)
    }
}

pub(super) fn merge_end_turn(prev: Option<&str>, next: &str) -> String {
    let Some(prev_str) = prev else { return next.to_string(); };
    let (Ok(pv), Ok(mut nv)) = (serde_json::from_str::<Value>(prev_str), serde_json::from_str::<Value>(next)) else {
        return next.to_string();
    };
    if let (Some(po), Some(no)) = (pv.as_object(), nv.as_object_mut()) {
        let from_mcp = po.get("_from_mcp_end_turn").and_then(Value::as_bool) == Some(true);
        if from_mcp {
            no.insert("_from_mcp_end_turn".into(), json!(true));
        }
        if po.get("done") == no.get("done") {
            let p_out = po.get("outcome").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let n_out = no.get("outcome").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let n_adds_new_media = (n_out.contains("![") && !p_out.contains("!["))
                || (n_out.contains("/api/files/") && !p_out.contains("/api/files/"));
            let preserve_out = !p_out.is_empty()
                && (n_out.is_empty()
                    || (from_mcp && p_out.len() >= 20 && n_out.len() < p_out.len() && !n_adds_new_media)
                    || (p_out.len() > n_out.len()
                        && p_out.len() >= 40
                        && !n_adds_new_media
                        && (n_out.split_whitespace().count() <= 24
                            || n_out.len() * 3 <= p_out.len() * 2
                            || (p_out.contains("![") && !n_out.contains("![")))));
            if preserve_out { no.insert("outcome".into(), json!(p_out)); }
            for k in ["outcome_diff", "reply", "why", "need"] {
                let p_s = po.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
                let n_s = no.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
                if !p_s.is_empty() && (n_s.is_empty() || (from_mcp && matches!(k, "why" | "need") && n_s.len() < p_s.len())) {
                    no.insert(k.into(), json!(p_s));
                }
            }
            for k in ["setting_controls", "influences", "fields"] {
                let n_empty = no.get(k).and_then(Value::as_array).is_none_or(Vec::is_empty);
                if n_empty {
                    if let Some(arr) = po.get(k).filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) { no.insert(k.into(), arr.clone()); }
                }
            }
        }
        let next_has_opts = no.get("options").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        if !next_has_opts {
            if let Some(opts) = po.get("options").filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
                no.insert("options".into(), opts.clone());
            }
        }
        if no.get("human_required").and_then(Value::as_bool) != Some(true)
            && po.get("human_required").and_then(Value::as_bool) == Some(true)
        {
            no.insert("human_required".into(), json!(true));
        }
        for k in ["task", "handled_by_ask_owner", "already_paused_checklist"] {
            if no.get(k).is_none_or(Value::is_null) {
                if let Some(v) = po.get(k).filter(|v| !v.is_null()) {
                    no.insert(k.into(), v.clone());
                }
            }
        }
        return nv.to_string();
    }
    next.to_string()
}
