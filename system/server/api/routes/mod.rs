//! Authenticated HTTP API route dispatch across domain-scoped handler modules.
use crate::{
    hive::Hive,
    http::{Req, Res},
};
use serde_json::Value;
use std::sync::Arc;

mod agents;
mod files_addons;
mod projects;
pub(in crate::api) mod rules;
pub(in crate::api) mod settings;
mod task_detail;
pub(in crate::api) mod task_logs;
mod tasks;

pub(in crate::api) fn dispatch(hive: &Arc<Hive>, req: &Req, parts: &[&str], b: &Value) -> Option<Res> {
    let m = req.method.as_str();
    if let Some(res) = settings::handle(hive, req, m, parts, b) { return Some(res); }
    if let Some(res) = projects::handle(hive, req, m, parts, b) { return Some(res); }
    if let Some(res) = tasks::handle(hive, req, m, parts, b) { return Some(res); }
    if let Some(res) = task_detail::handle(hive, req, m, parts, b) { return Some(res); }
    if let Some(res) = rules::handle(hive, req, m, parts, b) { return Some(res); }
    if let Some(res) = agents::handle(hive, req, m, parts, b) { return Some(res); }
    if let Some(res) = files_addons::handle(hive, req, m, parts, b) { return Some(res); }
    None
}
