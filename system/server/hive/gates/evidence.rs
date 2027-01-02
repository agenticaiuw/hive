//! TurnEvidence recording, JIT rule observation, and edited-path extraction.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    pub(crate) fn last_success_seq(&self, agent: i64) -> u64 {
        if agent <= 0 { 0 } else { self.current_evidence(agent).last_success_seq }
    }

    pub(crate) fn record_evidence(&self, agent: i64, edited: bool, cmd: &str, failed: Option<String>) {
        self.record_evidence_inner(agent, None, edited, cmd, failed);
    }

    fn record_evidence_inner(&self, agent: i64, expected_success_seq: Option<u64>, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 {
            return;
        }
        if failed.as_deref().is_some_and(Self::is_policy_gate_error) {
            return;
        }
        let ok = failed.is_none();
        self.with_evidence_mut(agent, |ev| {
            if edited {
                ev.last_success_seq = ev.last_success_seq.saturating_add(1);
                ev.edited = true;
                ev.ever_edited = true;
                ev.acceptance_verified = false;
                ev.verifier_done = false;
                for p in Self::extract_edited_paths(cmd) {
                    ev.edited_files.insert(p);
                }
            } else if let Some(e) = failed {
                if expected_success_seq.is_some_and(|seq| ev.last_success_seq > seq) {
                    return;
                }
                ev.last_failed = Some(e);
            } else {
                ev.last_success_seq = ev.last_success_seq.saturating_add(1);
                if is_git_mutating_command(cmd) {
                    ev.ever_edited = true;
                }
                if hive_rules::is_verify_command(cmd) {
                    ev.last_failed = None;
                    ev.edited = false;
                } else if !cmd.is_empty()
                    && ev.last_failed.as_deref().is_some_and(|prev| {
                        let bin = |s: &str| {
                            s.trim()
                                .trim_start_matches("$ ")
                                .split_once("-lc ")
                                .map(|(_, r)| r.trim().trim_matches(&['\'', '"'][..]))
                                .unwrap_or(s.trim())
                                .split_whitespace()
                                .next()
                                .unwrap_or("")
                                .to_ascii_lowercase()
                        };
                        let browser_recovered = prev.starts_with("browser_screenshot:")
                            && matches!(cmd, "browser_js" | "browser_read" | "browser_verify");
                        browser_recovered
                            || prev.starts_with(&format!("{cmd}:"))
                            || (!bin(cmd).is_empty() && bin(cmd) == bin(prev))
                            || (!ev.edited && matches!(cmd, "ui" | "memory" | "objects"))
                    })
                {
                    ev.last_failed = None;
                }
            }
        });
        if ok && (edited || !cmd.trim().is_empty()) {
            self.observe_worker_jit(agent, edited, cmd);
        }
    }

    pub(crate) fn observe_worker_jit(&self, agent: i64, edited: bool, cmd_or_paths: &str) -> Vec<i64> {
        let Some(tid) = self
            .db
            .get("select task_id from agents where id=?", args!(agent))
            .and_then(|r| r["task_id"].as_i64())
            .filter(|&n| n > 0)
        else {
            return vec![];
        };
        let Some(tr) = self.db.get("select * from tasks where id=?", args!(tid)) else {
            return vec![];
        };
        let ctx: Value = self
            .db
            .get("select context from requests where id=?", args!(tr["request_id"].clone()))
            .and_then(|r| serde_json::from_str(&s(&r["context"])).ok())
            .unwrap_or(json!({}));
        let scoped = ops::rules_for(self, &self.task_kinds(&tr), &s(&ctx["site"]), &s(&ctx["app"]), &s(&ctx["folder"]), &s(&tr["project"]));
        let paths = if edited { Self::extract_edited_paths(cmd_or_paths) } else { vec![] };
        let hits = if scoped.is_empty() {
            vec![]
        } else {
            self.with_evidence_mut(agent, |ev| {
                hive_rules::match_native_jit_rules(
                    &scoped,
                    &paths,
                    if edited { "edit_file" } else { "run_command" },
                    if edited { "" } else { cmd_or_paths },
                    edited,
                    &mut ev.seen_jit_rules,
                )
            })
        };
        let ids: Vec<i64> = hits.iter().filter_map(|r| r["id"].as_i64()).filter(|&i| i > 0).collect();
        if !ids.is_empty() {
            ops::record_rule_exposures(self, &ids);
            ops::record_telemetry_event(self, tid, agent, "before_edit", "shown", &ids, &[], &short(cmd_or_paths.trim(), 120));
            self.log(agent, tid, 0, "jit", &hits.iter().map(|r| hive_rules::format_rule_with_why(r)).collect::<Vec<_>>().join("\n"));
        }
        ids
    }

    pub(crate) fn record_evidence_for_epoch(&self, agent: i64, expected_epoch: u64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 || self.runner_epoch(agent) != expected_epoch {
            return;
        }
        self.record_evidence(agent, edited, cmd, failed);
    }

    pub(crate) fn record_evidence_for_call(&self, agent: i64, expected_epoch: u64, expected_success_seq: u64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 || self.runner_epoch(agent) != expected_epoch {
            return;
        }
        self.record_evidence_inner(agent, Some(expected_success_seq), edited, cmd, failed);
    }

    pub(crate) fn extract_edited_paths(raw: &str) -> Vec<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let p = s(&v["path"]);
            if !p.trim().is_empty() {
                return vec![p.trim().to_string()];
            }
        }
        let mut out = Vec::new();
        for part in trimmed.split(',') {
            let mut toks = part.split_whitespace();
            let first = toks.next().unwrap_or("");
            let candidate = if matches!(first, "Updated" | "Created" | "Deleted" | "Moved") {
                toks.next().unwrap_or("")
            } else {
                first
            };
            let clean = candidate.trim().trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | ';'));
            if !clean.is_empty() && (clean.contains('/') || clean.contains('.')) && !clean.starts_with('+') {
                out.push(clean.to_string());
            }
        }
        out
    }
}

fn is_git_mutating_command(cmd: &str) -> bool {
    let mut it = cmd.split_whitespace().peekable();
    while let Some(tok) = it.next() {
        if tok != "git" {
            continue;
        }
        while let Some(&next) = it.peek() {
            if matches!(next, "-C" | "-c" | "--git-dir" | "--work-tree") {
                it.next();
                it.next();
            } else if next.starts_with('-') {
                it.next();
            } else {
                return matches!(next, "commit" | "apply" | "cherry-pick" | "merge" | "rebase" | "am" | "revert" | "rm" | "mv");
            }
        }
    }
    false
}
