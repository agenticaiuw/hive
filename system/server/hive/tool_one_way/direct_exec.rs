//! Direct execution helpers for owner-approved one-way-door tool calls.
use super::super::Hive;
use hive_protocol::{short, str_val as s};
use serde_json::Value;
use std::sync::Arc;

impl Hive {
    pub(crate) fn is_direct_exec_tool(tool: &str) -> bool {
        matches!(
            tool,
            "mac_shell"
                | "windows_shell"
                | "mac_apple"
                | "mac_input"
                | "browser_click"
                | "browser_js"
                | "ui"
                | "rename_session"
                | "send_email"
                | "reply_or_forward_email"
                | "schedule_email"
                | "phone_send_sms"
        ) || tool.ends_with("_send_message")
    }

    pub(crate) fn clean_one_way_args(a: &Value) -> Value {
        let mut clean = a.clone();
        if let Some(m) = clean.as_object_mut() {
            m.remove("approval_id");
            m.remove("confirmed");
        }
        clean
    }

    pub(crate) fn one_way_hash(name: &str, a: &Value) -> String {
        let clean = Self::clean_one_way_args(a);
        crate::util::hash(&format!("{name}:{clean}"))
    }

    pub(crate) fn exec_direct_approval(
        self: &Arc<Self>,
        id: &str,
        task: i64,
        agent: i64,
        tool: &str,
        args: &Value,
        summary: &str,
        silent: bool,
        comment: &str,
    ) {
        // The owner explicitly approved this exact tool call; bypass the prompt-recording `add_tasks`
        // pre-gate while keeping `agent`/`task` intact for locks, node attribution, and logging.
        struct RestoreNeedsAddTask<'a> {
            hive: &'a Hive,
            agent: i64,
            saved: Option<String>,
        }
        impl Drop for RestoreNeedsAddTask<'_> {
            fn drop(&mut self) {
                if let Some(prev) = self.saved.take() {
                    self.hive.with_evidence_mut(self.agent, |ev| {
                        if ev.needs_add_task.is_none() {
                            ev.needs_add_task = Some(prev);
                        }
                    });
                }
            }
        }
        let saved_needs_add_task = if agent > 0 {
            self.with_evidence_mut(agent, |ev| ev.needs_add_task.take())
        } else {
            None
        };
        let restore = RestoreNeedsAddTask { hive: self, agent, saved: saved_needs_add_task };
        let (ok, output) = match self.tool_dispatch(tool, args, agent, task, false) {
            Ok(v) if !v["error"].is_null() => (false, s(&v["error"])),
            Ok(v) => (
                true,
                if v.is_string() {
                    s(&v)
                } else if !s(&v["text"]).is_empty() {
                    s(&v["text"])
                } else {
                    v.to_string()
                },
            ),
            Err(e) => (false, e),
        };
        drop(restore);
        let snippet = short(output.trim(), 1200);
        let line = if ok {
            if snippet.is_empty() {
                format!("Direct approval completed [{id}]: {summary}")
            } else {
                format!("Direct approval completed [{id}]: {summary}\n{snippet}")
            }
        } else {
            format!("Direct approval failed [{id}]: {summary}\n{snippet}")
        };
        self.log(agent, task, 0, "hive", &line);
        self.bump();
        if ok && silent && comment.is_empty() {
            return;
        }
        if task > 0 || agent > 0 {
            let extra = if comment.is_empty() {
                String::new()
            } else {
                format!(" Owner note: {comment}")
            };
            let note = if ok {
                format!("Owner APPROVED approval {id} ({tool}) and Hive already executed it directly: {}.{} Do not re-run this action; verify and continue.", short(&snippet, 600), extra)
            } else {
                format!("Owner APPROVED approval {id} ({tool}) and Hive ran it directly, but it failed: {}.{}", short(&snippet, 600), extra)
            };
            self.notify_agent_event(agent, task, "approval", &note);
        }
    }
}
