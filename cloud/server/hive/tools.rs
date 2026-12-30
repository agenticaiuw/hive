//! HTTP MCP server handler, device/orchestrator tool dispatch, one-way door approvals, and loop breaker.
#[path = "task_discipline.rs"]
mod task_discipline;

mod add_tasks;
mod add_tasks_validate;
mod builtin_tools;
mod device_calls;
mod dispatch;
mod end_tasks;
mod footprints;
mod mcp_handler;
mod node_dispatch;
mod tool_guards;
