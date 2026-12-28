//! Deterministic server-side registry & auto-close for agent-opened browser tabs (#4189).

use super::Hive;
use crate::{args, db::now};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TrackedAgentTab {
    pub node_id: String,
    pub tab_id: i64,
    pub url: String,
    pub keep_open: bool,
    pub opened_at: i64,
}

/// Normalizes a browser URL for deterministic deduplication across `browser_open` calls (#4238):
/// lowercases scheme+host, strips default `:80`/`:443` ports, strips trailing path slash (except `/`),
/// preserves query strings, and keeps hash fragments only for SPA routes (`#/` or `#!`).
pub(crate) fn normalize_browser_url(raw: &str) -> String {
    let t = raw.trim();
    let Some((scheme_raw, rest)) = t.split_once("://") else { return String::new(); };
    let scheme = scheme_raw.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") { return String::new(); }
    let (before_hash, hash) = match rest.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let (before_query, query) = match before_hash.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (before_hash, None),
    };
    let (authority_raw, path_raw) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, "/"),
    };
    let mut authority = authority_raw.to_ascii_lowercase();
    if scheme == "http" { authority = authority.strip_suffix(":80").unwrap_or(&authority).to_string(); }
    else if scheme == "https" { authority = authority.strip_suffix(":443").unwrap_or(&authority).to_string(); }
    if authority.is_empty() { return String::new(); }
    let mut path = if path_raw.is_empty() { "/" } else { path_raw };
    while path.len() > 1 && path.ends_with('/') { path = &path[..path.len() - 1]; }
    let mut out = format!("{scheme}://{authority}{path}");
    if let Some(q) = query.filter(|q| !q.is_empty()) { out.push('?'); out.push_str(q); }
    if let Some(h) = hash.filter(|h| h.starts_with('/') || h.starts_with('!')) { out.push('#'); out.push_str(h); }
    out
}

impl Hive {
    /// Extracts a browser tab ID from either a structured JSON payload (`tab`, `tab_id`, `tabId`, `id`)
    /// or the extension's text response format (`"Tab <id>: <title>\n<url>"`).
    pub(crate) fn extract_browser_tab_id(r: &Value) -> Option<i64> {
        for key in ["tab", "tab_id", "tabId", "id"] {
            if let Some(id) = r[key].as_i64().filter(|&n| n > 0) {
                return Some(id);
            }
        }
        let raw_out = if r.is_string() { s(r) } else { s(&r["text"]) };
        raw_out
            .trim_start()
            .strip_prefix("Tab ")
            .and_then(|rest| rest.split(':').next())
            .and_then(|n| n.trim().parse::<i64>().ok())
            .filter(|&n| n > 0)
    }

    /// Registers (or updates) an agent-opened browser tab under `task_id`.
    /// Preserves non-empty `node_id`, `url`, and `keep_open=true` across tab updates or task reassignments.
    pub(crate) fn register_agent_tab(&self, task_id: i64, node_id: &str, tab_id: i64, keep_open: bool) {
        self.register_agent_tab_with_url(task_id, node_id, tab_id, "", keep_open);
    }

    pub(crate) fn register_agent_tab_with_url(&self, task_id: i64, node_id: &str, tab_id: i64, url: &str, keep_open: bool) {
        if task_id <= 0 || tab_id <= 0 {
            return;
        }
        let ts = now();
        let mut nid = node_id.trim().to_string();
        let mut norm_u = normalize_browser_url(url);
        let mut eff_keep = keep_open;
        let mut tabs = self.agent_tabs.lock().unwrap();
        for (other_tid, list) in tabs.iter_mut() {
            if *other_tid == task_id {
                continue;
            }
            if let Some(pos) = list.iter().position(|e| e.tab_id == tab_id && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid)) {
                let prev = list.remove(pos);
                if nid.is_empty() && !prev.node_id.is_empty() {
                    nid = prev.node_id;
                }
                if norm_u.is_empty() && !prev.url.is_empty() {
                    norm_u = prev.url;
                }
                eff_keep = eff_keep || prev.keep_open;
            }
        }
        tabs.retain(|t, list| *t == task_id || !list.is_empty());
        let list = tabs.entry(task_id).or_default();
        if let Some(existing) = list.iter_mut().find(|e| e.tab_id == tab_id && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid)) {
            if existing.node_id.is_empty() && !nid.is_empty() {
                existing.node_id = nid;
            }
            if !norm_u.is_empty() {
                existing.url = norm_u;
            }
            existing.keep_open = existing.keep_open || eff_keep;
        } else {
            list.push(TrackedAgentTab { node_id: nid, tab_id, url: norm_u, keep_open: eff_keep, opened_at: ts });
        }
    }

    /// Finds an already-tracked live `[Hive agent]` tab on `node_id` matching the normalized `url` (#4238).
    pub(crate) fn find_reusable_agent_tab_for_url(&self, node_id: &str, url: &str) -> Option<i64> {
        let want = normalize_browser_url(url);
        if want.is_empty() { return None; }
        let nid = node_id.trim();
        let tabs = self.agent_tabs.lock().unwrap();
        let mut best: Option<(i64, i64)> = None;
        for list in tabs.values() {
            for e in list {
                if !e.url.is_empty() && e.url == want && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid) {
                    if best.is_none_or(|(_, ts)| e.opened_at >= ts) {
                        best = Some((e.tab_id, e.opened_at));
                    }
                }
            }
        }
        best.map(|(id, _)| id)
    }

    /// Removes a closed tab from the registry (called on explicit `browser_close`).
    pub(crate) fn unregister_agent_tab(&self, node_id: &str, tab_id: i64) {
        if tab_id <= 0 {
            return;
        }
        let nid = node_id.trim();
        let mut tabs = self.agent_tabs.lock().unwrap();
        for list in tabs.values_mut() {
            list.retain(|e| !(e.tab_id == tab_id && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid)));
        }
        tabs.retain(|_, list| !list.is_empty());
    }

    /// Reassigns a browser tab to `task_id` when log routing resolves a more specific active task,
    /// preserving any recorded `node_id` and `keep_open` flag.
    pub(crate) fn reassign_agent_tab_task(&self, task_id: i64, tab_id: i64) {
        if task_id <= 0 || tab_id <= 0 {
            return;
        }
        self.register_agent_tab(task_id, "", tab_id, false);
    }

    /// Deterministically dispatches best-effort async `browser_close` for every non-`keep_open`
    /// tracked tab owned by `task`. Returns the number of tabs scheduled to close.
    pub(crate) fn close_agent_tabs(self: &Arc<Self>, task: i64, reason: &str) -> usize {
        if task <= 0 {
            return 0;
        }
        let drop_keep_open = matches!(
            reason,
            "finish_done" | "end_tasks" | "drop_task" | "drop_sibling" | "scheduler_sweep" | "turn_release"
        );
        let to_close: Vec<TrackedAgentTab> = {
            let mut map = self.agent_tabs.lock().unwrap();
            let Some(entries) = map.remove(&task) else {
                return 0;
            };
            let (kept, closeable): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.keep_open);
            if !kept.is_empty() && !drop_keep_open {
                map.insert(task, kept);
            }
            closeable
        };
        if to_close.is_empty() {
            return 0;
        }
        let count = to_close.len();
        let hive = Arc::clone(self);
        let reason_owned = reason.to_string();
        std::thread::spawn(move || {
            for tab in to_close {
                let node = if !tab.node_id.is_empty() {
                    hive.db.get("select id, kind, name, seen, tools from nodes where id=?", args!(tab.node_id.clone()))
                } else {
                    hive.db.get("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc limit 1", &[])
                };
                if let Some(node) = node {
                    let nid = s(&node["id"]);
                    match hive.call_node(&node, "browser_close", &json!({"tab": tab.tab_id}), 0, 15) {
                        Ok(_) => eprintln!("[browser_tabs] auto-closed tab {} on {} for task #{task} ({reason_owned})", tab.tab_id, nid),
                        Err(e) => eprintln!("[browser_tabs] auto-close tab {} on {} for task #{task} ({reason_owned}) skipped: {e}", tab.tab_id, nid),
                    }
                }
            }
        });
        count
    }

    /// Closes all tracked non-`keep_open` tabs across tasks owned by `agent`.
    /// When `only_non_working` is true, tabs belonging to tasks still in `status='working'` are preserved.
    pub(crate) fn close_agent_tabs_for_agent(self: &Arc<Self>, agent: i64, reason: &str, only_non_working: bool) -> usize {
        if agent <= 0 {
            return 0;
        }
        let sql = if only_non_working {
            "select id from tasks where agent_id=? and status!='working'"
        } else {
            "select id from tasks where agent_id=?"
        };
        let mut closed = 0usize;
        for row in self.db.all(sql, args!(agent)) {
            if let Some(tid) = row["id"].as_i64().filter(|&n| n > 0) {
                closed += self.close_agent_tabs(tid, reason);
            }
        }
        closed
    }

    /// Scheduler sweep: closes leaked non-`keep_open` tabs for any tracked task that has reached a
    /// terminal, idle, paused, or crashed state (and prunes stale `keep_open` entries for done/dropped tasks).
    pub(crate) fn sweep_terminal_agent_tabs(self: &Arc<Self>) -> usize {
        let tracked_tids: Vec<i64> = self.agent_tabs.lock().unwrap().keys().copied().collect();
        if tracked_tids.is_empty() {
            return 0;
        }
        let mut closed = 0usize;
        for tid in tracked_tids {
            let row = self.db.get("select status, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(tid));
            let Some(row) = row else {
                closed += self.close_agent_tabs(tid, "scheduler_sweep");
                continue;
            };
            let st = s(&row["status"]);
            if matches!(st.as_str(), "done" | "dropped" | "idle") {
                closed += self.close_agent_tabs(tid, "scheduler_sweep");
                continue;
            }
            if st == "needs" {
                closed += self.close_agent_tabs(tid, "scheduler_sweep_needs");
                continue;
            }
            if st == "working" {
                let aid = row["agent_id"].as_i64().unwrap_or(0);
                if aid > 0 && !self.running.lock().unwrap().contains_key(&aid) {
                    let ag_working = self
                        .db
                        .get("select status, kind, coalesce(role,'') as role from agents where id=?", args!(aid))
                        .is_some_and(|a| {
                            s(&a["status"]) == "working"
                                || ((s(&a["kind"]) == "claude" || s(&a["role"]) == "external")
                                    && self.is_external_recently_active(aid, 180_000))
                        });
                    if !ag_working {
                        closed += self.close_agent_tabs(tid, "scheduler_sweep");
                    }
                }
            }
        }
        closed
    }
}
