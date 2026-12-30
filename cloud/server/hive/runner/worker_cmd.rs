use super::env::{base_cmd, worker_hook_settings};
use super::agy_model_args;
use crate::hive::{end_schema, warm_pool::AgyHomeLease, Engine, Hive};
use hive_protocol::short;
use serde_json::json;
use std::path::Path;
use std::process::Command;

pub(super) struct WorkerCmdSpec<'a> {
    pub eng: &'a Engine,
    pub cwd: &'a Path,
    pub agent: i64,
    pub token: &'a str,
    pub mcp_url: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub thread: &'a str,
    pub sys: &'a str,
    pub turn_text: String,
    pub fresh: bool,
    pub rollover: bool,
}

impl Hive {
    pub(super) fn build_worker_turn_cmd(
        &self,
        spec: WorkerCmdSpec<'_>,
    ) -> Result<(Command, String, Option<AgyHomeLease>), String> {
        let mut agy_lease: Option<AgyHomeLease> = None;
        let (cmd, prompt) = match spec.eng {
            Engine::Claude { cmd, env } => {
                let mut c = base_cmd(cmd, env, spec.cwd);
                c.envs(self.warm_pool.cached_build_env(env));
                let worker_settings = worker_hook_settings();
                c.env("HIVE_AGENT_ID", spec.agent.to_string());
                c.args([
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                    "--strict-mcp-config",
                    "--settings",
                    &worker_settings,
                    "--model",
                    spec.model,
                    "--effort",
                    spec.effort,
                    "--append-system-prompt",
                    spec.sys,
                    "--mcp-config",
                    &json!({"mcpServers":{"hive":{"type":"http","url":spec.mcp_url}}}).to_string(),
                ]);
                if !spec.fresh {
                    c.args(["--resume", spec.thread]);
                }
                (c, spec.turn_text)
            }
            Engine::Codex { cmd, env } => {
                let schema_file = self.warm_pool.cached_schema("end", &end_schema().to_string())?;
                let mut c = base_cmd(cmd, env, spec.cwd);
                c.envs(self.warm_pool.cached_build_env(env));
                c.arg("exec");
                if !spec.fresh {
                    c.arg("resume");
                }
                c.args([
                    "--json",
                    "--ignore-user-config",
                    "--skip-git-repo-check",
                    "--dangerously-bypass-approvals-and-sandbox",
                    "-m",
                    spec.model,
                    "-c",
                    &format!("model_reasoning_effort=\"{}\"", spec.effort),
                    "-c",
                    &format!("mcp_servers.hive.url=\"{}\"", spec.mcp_url),
                    "-c",
                    "mcp_servers.hive.tool_timeout_sec=1200",
                    "--output-schema",
                    &schema_file.to_string_lossy(),
                ]);
                if spec.fresh {
                    c.args(["-C", &spec.cwd.to_string_lossy(), "-"]);
                    (c, format!("{}\n\n{}", spec.sys, spec.turn_text))
                } else {
                    c.args([spec.thread, "-"]);
                    (c, spec.turn_text)
                }
            }
            Engine::Antigravity { cmd, env } => {
                let schema_file = self.warm_pool.cached_schema("end", &end_schema().to_string())?;
                let (lease, e) = self.warm_pool.acquire_agy_home(env, spec.token, Some(spec.mcp_url))?;
                agy_lease = lease;
                let mut c = base_cmd(cmd, &e, spec.cwd);
                c.envs(self.warm_pool.cached_build_env(env));
                c.args(["--output-format", "stream-json", "--dangerously-skip-permissions", "--disable-slash-commands", "--json-schema", &schema_file.to_string_lossy()]);
                agy_model_args(&mut c, spec.model, spec.effort);
                if !spec.fresh {
                    c.args(["--conversation", spec.thread]);
                }
                let body = if spec.rollover { format!("Context rolled over cleanly to a fresh thread — check saved Hive objects/memory/files and continue without duplicating saved items.\n\n{}", spec.turn_text) } else { spec.turn_text };
                let msg = if spec.fresh {
                    // Always preserve the full latest owner turn (`body`); trim only excess historical `sys` prefix when hitting argv size limits.
                    let max_total = 110_000usize;
                    let body_len = body.chars().count();
                    let sys_budget = max_total.saturating_sub(body_len.min(95_000) + 4);
                    let sys_fit = if spec.sys.chars().count() > sys_budget { short(spec.sys, sys_budget) } else { spec.sys.to_string() };
                    let body_fit = if body_len > max_total.saturating_sub(sys_fit.chars().count() + 4) {
                        short(&body, max_total.saturating_sub(sys_fit.chars().count() + 4))
                    } else {
                        body
                    };
                    format!("{sys_fit}\n\n{body_fit}")
                } else {
                    short(&body, 110_000)
                };
                c.args(["--print", &msg]);
                (c, String::new())
            }
        };
        Ok((cmd, prompt, agy_lease))
    }
}
