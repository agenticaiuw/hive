//! Deterministic server-side registry & auto-close for agent-opened browser tabs (#4189, #4717).

use super::{node_online, Hive};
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
    let (before_hash, hash) = match rest.split_once('#') { Some((a, b)) => (a, Some(b)), None => (rest, None) };
    let (before_query, query) = match before_hash.split_once('?') { Some((a, b)) => (a, Some(b)), None => (before_hash, None) };
    let (authority_raw, path_raw) = match before_query.find('/') { Some(idx) => (&before_query[..idx], &before_query[idx..]), None => (before_query, "/") };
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
    /// Hydrates tracked browser tabs from SQLite on server startup (#4717).
    pub(crate) fn hydrate_agent_tabs(&self) {
        let rows = self.db.all("select task_id, node_id, tab_id, url, keep_open, opened_at from agent_tabs order by opened_at asc", &[]);
        let mut map = self.agent_tabs.lock().unwrap();
        for r in rows {
            let (tid, tab_id) = (r["task_id"].as_i64().unwrap_or(0), r["tab_id"].as_i64().unwrap_or(0));
            if tid <= 0 || tab_id <= 0 { continue; }
            let entry = TrackedAgentTab { node_id: s(&r["node_id"]), tab_id, url: s(&r["url"]), keep_open: r["keep_open"].as_i64().unwrap_or(0) != 0, opened_at: r["opened_at"].as_i64().unwrap_or(0) };
            let list = map.entry(tid).or_default();
            if !list.iter().any(|e| e.tab_id == entry.tab_id && e.node_id == entry.node_id) { list.push(entry); }
        }
    }

    fn persist_agent_tab(&self, task_id: i64, tab: &TrackedAgentTab) {
        self.db.run("delete from agent_tabs where tab_id=? and (node_id=? or node_id='' or ?='') and task_id!=?", args!(tab.tab_id, tab.node_id.clone(), tab.node_id.clone(), task_id));
        self.db.run("insert into agent_tabs(task_id, node_id, tab_id, url, keep_open, opened_at) values(?,?,?,?,?,?) on conflict(task_id, node_id, tab_id) do update set url=case when excluded.url!='' then excluded.url else agent_tabs.url end, keep_open=max(agent_tabs.keep_open, excluded.keep_open)", args!(task_id, tab.node_id.clone(), tab.tab_id, tab.url.clone(), i64::from(tab.keep_open), tab.opened_at));
    }

    pub(crate) fn prune_closed_tab(&self, task_id: i64, node_id: &str, tab_id: i64) {
        let nid = node_id.trim();
        self.db.run("delete from agent_tabs where task_id=? and tab_id=? and (?='' or node_id='' or node_id=?)", args!(task_id, tab_id, nid, nid));
    }

    fn restore_pending_agent_tab(&self, task: i64, tab: TrackedAgentTab) {
        let mut map = self.agent_tabs.lock().unwrap();
        let list = map.entry(task).or_default();
        if !list.iter().any(|e| e.tab_id == tab.tab_id && e.node_id == tab.node_id) { list.push(tab); }
    }

    /// Extracts a browser tab ID from either a structured JSON payload (`tab`, `tab_id`, `tabId`, `id`)
    /// or the extension's text response format (`"Tab <id>: <title>\n<url>"`).
    pub(crate) fn extract_browser_tab_id(r: &Value) -> Option<i64> {
        for key in ["tab", "tab_id", "tabId", "id"] {
            if let Some(id) = r[key].as_i64().filter(|&n| n > 0) { return Some(id); }
        }
        let raw_out = if r.is_string() { s(r) } else { s(&r["text"]) };
        raw_out.trim_start().strip_prefix("Tab ").and_then(|rest| rest.split(':').next()).and_then(|n| n.trim().parse::<i64>().ok()).filter(|&n| n > 0)
    }

    /// Registers (or updates) an agent-opened browser tab under `task_id`.
    /// Preserves non-empty `node_id`, `url`, and `keep_open=true` across tab updates or task reassignments.
    pub(crate) fn register_agent_tab(&self, task_id: i64, node_id: &str, tab_id: i64, keep_open: bool) {
        self.register_agent_tab_with_url(task_id, node_id, tab_id, "", keep_open);
    }

    pub(crate) fn register_agent_tab_with_url(&self, task_id: i64, node_id: &str, tab_id: i64, url: &str, keep_open: bool) {
        if task_id <= 0 || tab_id <= 0 { return; }
        let (ts, mut nid, mut norm_u, mut eff_keep, mut opened_at) = (now(), node_id.trim().to_string(), normalize_browser_url(url), keep_open, now());
        let stored = {
            let mut tabs = self.agent_tabs.lock().unwrap();
            for (other_tid, list) in tabs.iter_mut() {
                if *other_tid == task_id { continue; }
                if let Some(pos) = list.iter().position(|e| e.tab_id == tab_id && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid)) {
                    let prev = list.remove(pos);
                    if nid.is_empty() && !prev.node_id.is_empty() { nid = prev.node_id; }
                    if norm_u.is_empty() && !prev.url.is_empty() { norm_u = prev.url; }
                    eff_keep = eff_keep || prev.keep_open;
                    if prev.opened_at > 0 { opened_at = prev.opened_at; }
                }
            }
            tabs.retain(|t, list| *t == task_id || !list.is_empty());
            let list = tabs.entry(task_id).or_default();
            if let Some(existing) = list.iter_mut().find(|e| e.tab_id == tab_id && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid)) {
                if existing.node_id.is_empty() && !nid.is_empty() { existing.node_id = nid; }
                if !norm_u.is_empty() { existing.url = norm_u; }
                existing.keep_open = existing.keep_open || eff_keep;
                existing.clone()
            } else {
                let entry = TrackedAgentTab { node_id: nid, tab_id, url: norm_u, keep_open: eff_keep, opened_at: ts.min(opened_at) };
                list.push(entry.clone());
                entry
            }
        };
        self.persist_agent_tab(task_id, &stored);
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
                    if best.is_none_or(|(_, ts)| e.opened_at >= ts) { best = Some((e.tab_id, e.opened_at)); }
                }
            }
        }
        best.map(|(id, _)| id)
    }

    /// Removes a closed tab from the registry (called on explicit `browser_close`).
    pub(crate) fn unregister_agent_tab(&self, node_id: &str, tab_id: i64) {
        if tab_id <= 0 { return; }
        let nid = node_id.trim();
        {
            let mut tabs = self.agent_tabs.lock().unwrap();
            for list in tabs.values_mut() {
                list.retain(|e| !(e.tab_id == tab_id && (nid.is_empty() || e.node_id.is_empty() || e.node_id == nid)));
            }
            tabs.retain(|_, list| !list.is_empty());
        }
        self.db.run("delete from agent_tabs where tab_id=? and (?='' or node_id='' or node_id=?)", args!(tab_id, nid, nid));
    }

    /// Reassigns a browser tab to `task_id` when log routing resolves a more specific active task,
    /// preserving any recorded `node_id` and `keep_open` flag.
    pub(crate) fn reassign_agent_tab_task(&self, task_id: i64, tab_id: i64) {
        if task_id > 0 && tab_id > 0 { self.register_agent_tab(task_id, "", tab_id, false); }
    }

    /// Deterministically dispatches best-effort async `browser_close` for every non-`keep_open`
    /// tracked tab owned by `task`. Returns the number of tabs scheduled to close.
    pub(crate) fn close_agent_tabs(self: &Arc<Self>, task: i64, reason: &str) -> usize {
        self.close_agent_tabs_for_task(task, reason)
    }

    /// Closes tracked tabs for `task` with `res["error"]` inspection, `{task_id, url}` fallback for
    /// Safari renumbered IDs, and offline deferral keeping SQLite rows pending-reap (#4717).
    pub(crate) fn close_agent_tabs_for_task(self: &Arc<Self>, task: i64, reason: &str) -> usize {
        if task <= 0 { return 0; }
        let drop_keep_open = matches!(reason, "finish_done" | "end_tasks" | "drop_task" | "drop_sibling" | "scheduler_sweep" | "turn_release");
        let (to_close, kept_count): (Vec<TrackedAgentTab>, usize) = {
            let mut map = self.agent_tabs.lock().unwrap();
            let Some(entries) = map.remove(&task) else { return 0; };
            let (kept, closeable): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.keep_open);
            let klen = kept.len();
            if !kept.is_empty() && !drop_keep_open { map.insert(task, kept); }
            (closeable, klen)
        };
        if drop_keep_open && kept_count > 0 { self.db.run("delete from agent_tabs where task_id=? and keep_open=1", args!(task)); }
        if to_close.is_empty() { return 0; }
        let (mut online_tabs, mut offline_tabs) = (Vec::new(), Vec::new());
        for tab in to_close {
            let node = if !tab.node_id.is_empty() { self.db.get("select id, kind, name, seen, tools from nodes where id=?", args!(tab.node_id.clone())) }
                else { self.db.get("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc limit 1", &[]) };
            if node.as_ref().is_some_and(node_online) { online_tabs.push((tab, node.unwrap())); } else { offline_tabs.push(tab); }
        }
        for t in offline_tabs { self.restore_pending_agent_tab(task, t); }
        if online_tabs.is_empty() { return 0; }
        let count = online_tabs.len();
        let (hive, reason_owned) = (Arc::clone(self), reason.to_string());
        std::thread::spawn(move || {
            for (tab, node) in online_tabs {
                let nid = s(&node["id"]);
                match hive.call_node(&node, "browser_close", &json!({"tab": tab.tab_id, "task_id": task, "url": tab.url, "_auto_close": true}), 0, 15) {
                    Ok(v) if s(&v["error"]).is_empty() => {
                        hive.prune_closed_tab(task, &tab.node_id, tab.tab_id);
                        eprintln!("[browser_tabs] auto-closed tab {} on {} for task #{task} ({reason_owned})", tab.tab_id, nid);
                    }
                    Ok(v) => match hive.call_node(&node, "browser_close", &json!({"tab": 0, "task_id": task, "url": tab.url, "_auto_close": true}), 0, 15) {
                        Ok(rv) if s(&rv["error"]).is_empty() => {
                            hive.prune_closed_tab(task, &tab.node_id, tab.tab_id);
                            eprintln!("[browser_tabs] auto-closed renumbered tab (was {}) on {} for task #{task} ({reason_owned})", tab.tab_id, nid);
                        }
                        Ok(rv) => {
                            eprintln!("[browser_tabs] auto-close tab {} on {} for task #{task} ({reason_owned}) skipped: {}; fallback: {}", tab.tab_id, nid, s(&v["error"]), s(&rv["error"]));
                            hive.prune_closed_tab(task, &tab.node_id, tab.tab_id);
                        }
                        Err(e) => { eprintln!("[browser_tabs] auto-close tab {} deferred: {e}", tab.tab_id); hive.restore_pending_agent_tab(task, tab); }
                    },
                    Err(e) => { eprintln!("[browser_tabs] auto-close tab {} deferred: {e}", tab.tab_id); hive.restore_pending_agent_tab(task, tab); }
                }
            }
        });
        count
    }

    /// Closes all tracked non-`keep_open` tabs across tasks owned by `agent`.
    /// When `only_non_working` is true, tabs belonging to tasks still in `status='working'` are preserved.
    pub(crate) fn close_agent_tabs_for_agent(self: &Arc<Self>, agent: i64, reason: &str, only_non_working: bool) -> usize {
        if agent <= 0 { return 0; }
        let sql = if only_non_working { "select id from tasks where agent_id=? and status!='working'" } else { "select id from tasks where agent_id=?" };
        let mut closed = 0usize;
        for row in self.db.all(sql, args!(agent)) {
            if let Some(tid) = row["id"].as_i64().filter(|&n| n > 0) { closed += self.close_agent_tabs(tid, reason); }
        }
        closed
    }

    /// Scheduler sweep: closes leaked non-`keep_open` tabs for any tracked task that has reached a
    /// terminal, idle, paused, or crashed state (and prunes stale `keep_open` entries for done/dropped tasks).
    pub(crate) fn sweep_terminal_agent_tabs(self: &Arc<Self>) -> usize {
        let tracked_tids: Vec<i64> = self.agent_tabs.lock().unwrap().keys().copied().collect();
        if tracked_tids.is_empty() { return 0; }
        let mut closed = 0usize;
        for tid in tracked_tids {
            let Some(row) = self.db.get("select status, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(tid)) else {
                closed += self.close_agent_tabs(tid, "scheduler_sweep");
                continue;
            };
            let st = s(&row["status"]);
            if matches!(st.as_str(), "done" | "dropped" | "idle") { closed += self.close_agent_tabs(tid, "scheduler_sweep"); continue; }
            if st == "needs" { closed += self.close_agent_tabs(tid, "scheduler_sweep_needs"); continue; }
            if st == "working" {
                let aid = row["agent_id"].as_i64().unwrap_or(0);
                if aid > 0 && !self.running.lock().unwrap().contains_key(&aid) {
                    let ag_working = self.db.get("select status, kind, coalesce(role,'') as role from agents where id=?", args!(aid)).is_some_and(|a| {
                        s(&a["status"]) == "working" || ((s(&a["kind"]) == "claude" || s(&a["role"]) == "external") && self.is_external_recently_active(aid, 180_000))
                    });
                    if !ag_working { closed += self.close_agent_tabs(tid, "scheduler_sweep"); }
                }
            }
        }
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    #[test]
    fn agent_tabs_persist_across_restart_retry_fallback_and_defer_when_offline() {
        let state = std::env::temp_dir().join(format!("hive-4717-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
        let db_str = state.join("hive.db").to_string_lossy().into_owned();
        {
            let h1 = Hive::new(Db::open(&db_str), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
            h1.register_agent_tab_with_url(4660, "browser-safari", 1245553, "https://console.cloud.google.com/auth/scopes?project=p1", false);
            assert_eq!(h1.db.all("select * from agent_tabs where task_id=4660", &[]).len(), 1);
        }
        let h2 = Hive::new(Db::open(&db_str), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        assert_eq!(h2.find_reusable_agent_tab_for_url("browser-safari", "https://console.cloud.google.com/auth/scopes?project=p1"), Some(1245553));
        h2.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('browser-safari','browser','Safari','',?,?,'2.0.1327','{}')", args!(json!([{"name":"browser_close"}]).to_string(), now() - 300_000));
        assert_eq!(h2.close_agent_tabs_for_task(4660, "finish_done"), 0);
        assert_eq!(h2.db.all("select * from agent_tabs where task_id=4660", &[]).len(), 1, "offline close must keep SQLite row pending-reap");
        assert!(h2.db.all("select * from calls where node='browser-safari'", &[]).is_empty());

        h2.db.run("update nodes set seen=? where id='browser-safari'", args!(now()));
        let h2_bg = Arc::clone(&h2);
        let responder = std::thread::spawn(move || {
            let (mut saw_direct, mut saw_fallback) = (false, false);
            for _ in 0..400 {
                for r in h2_bg.db.all("select id, args from calls where node='browser-safari' and tool='browser_close' and status='queued' order by id asc", &[]) {
                    let (cid, a) = (r["id"].as_i64().unwrap(), serde_json::from_str::<Value>(&s(&r["args"])).unwrap_or(json!({})));
                    if a["tab"].as_i64() == Some(1245553) {
                        saw_direct = true;
                        h2_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"error":"Refused to run browser_close on tab 1245553: that tab was opened by the owner"}).to_string(), cid));
                        h2_bg.bump();
                    } else if a["tab"].as_i64() == Some(0) && a["task_id"].as_i64() == Some(4660) && s(&a["url"]).contains("/auth/scopes") {
                        saw_fallback = true;
                        h2_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"closed":true,"tab":1259576,"text":"Closed tab 1259576."}).to_string(), cid));
                        h2_bg.bump();
                    }
                }
                if saw_direct && saw_fallback { break; }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            (saw_direct, saw_fallback)
        });
        assert_eq!(h2.close_agent_tabs_for_task(4660, "scheduler_sweep"), 1);
        let (saw_direct, saw_fallback) = responder.join().unwrap();
        assert!(saw_direct && saw_fallback, "must retry with {{tab:0, task_id, url}} when direct tab close returns error");
        for _ in 0..200 { if h2.db.all("select * from agent_tabs where task_id=4660", &[]).is_empty() { break; } std::thread::sleep(std::time::Duration::from_millis(5)); }
        assert!(h2.db.all("select * from agent_tabs where task_id=4660", &[]).is_empty(), "succeeded fallback close must prune SQLite row");
        let _ = std::fs::remove_dir_all(&state);
    }
}
