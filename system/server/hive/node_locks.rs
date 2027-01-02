//! Device/file locks, shared file storage, recent duplicate-task lookup, and session lease bridges.
use super::{session_leases, Hive};
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

impl Hive {
    pub fn take_lock(&self, name: &str, agent: i64) -> Result<(), String> {
        let got = self.wait_until(120_000, || {
            let mut l = self.locks.lock().unwrap();
            match l.get(name) {
                Some((h, _)) if *h != agent => None,
                _ => {
                    l.insert(name.into(), (agent, now()));
                    Some(())
                }
            }
        });
        got.ok_or_else(|| {
            let h = self.locks.lock().unwrap().get(name).map(|x| x.0).unwrap_or(0);
            let holder = self
                .db
                .get("select t.id, t.title from agents a join tasks t on t.id=a.task_id where a.id=?", args!(h))
                .map(|r| format!("#{} {}", r["id"], s(&r["title"])))
                .unwrap_or_default();
            format!("The {name} is in use by task {holder}; try again or handoff to that task.")
        })
    }

    pub fn lock_files(&self, files: &[String], agent: i64) -> Result<Value, String> {
        let root_norm = self.repo.as_ref().map(|r| hive_protocol::normalize_rel_path(&r.to_string_lossy())).unwrap_or_default();
        let root_pre = (!root_norm.is_empty()).then(|| format!("{root_norm}/"));
        let mut files: Vec<String> = files
            .iter()
            .map(|f| {
                let n = hive_protocol::normalize_rel_path(f);
                root_pre.as_deref().and_then(|p| n.strip_prefix(p)).unwrap_or(&n).to_string()
            })
            .filter(|f| !f.is_empty())
            .collect();
        files.sort();
        files.dedup();
        if files.is_empty() {
            return Err("Name the files to lock.".into());
        }
        let mut locks = self.locks.lock().unwrap();
        if let Some((f, h)) = files
            .iter()
            .find_map(|f| locks.get(&format!("file {f}")).filter(|h| h.0 != agent).map(|h| (f.clone(), h.0)))
        {
            return Err(format!("{f} is locked by agent {h}; wait or handoff."));
        }
        let t = now();
        for f in &files {
            locks.insert(format!("file {f}"), (agent, t));
        }
        drop(locks);
        self.bump();
        Ok(json!(format!("Locked {}. No other worker can lock them until your turn ends.", files.join(", "))))
    }

    pub fn release_all(self: &Arc<Self>, agent: i64) {
        crate::ops::expire_takeover_approvals(self, agent);
        self.close_agent_tabs_for_agent(agent, "turn_release", false);
        let (t0, mut macs) = (now(), vec![]);
        self.locks.lock().unwrap().retain(|lock, v| {
            if v.0 != agent {
                return true;
            }
            lock.strip_suffix(" input")
                .and_then(|id| self.db.get("select * from nodes where id=? and kind='mac'", args!(id)))
                .map(|node| macs.push((lock.clone(), node)))
                .is_some()
        });
        for (lock, node) in macs {
            let me = self.clone();
            std::thread::spawn(move || {
                me.call_node(&node, "mac_hand_back", &json!({}), agent, 30).ok();
                me.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent && v.1 <= t0));
                me.bump();
            });
        }
        self.bump();
    }

    pub fn locks(&self) -> Value {
        json!(self
            .locks
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| json!({ "lock": k, "agent": v.0, "since": v.1 }))
            .collect::<Vec<_>>())
    }

    pub fn save_file(&self, name: &str, data: &[u8], node: &str) -> PathBuf {
        let clean: String =
            name.chars().map(|c| if c.is_alphanumeric() || ".-_ ".contains(c) { c } else { '_' }).collect();
        let id =
            self.db.run("insert into files(name,size,node,at) values(?,?,?,?)", args!(clean, data.len(), node, now()));
        let dir = self.state.join("files");
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join(format!("{id}-{clean}"));
        std::fs::write(&path, data).ok();
        self.bump();
        path
    }

    pub(crate) fn find_recent_duplicate_task(
        &self,
        agent: i64,
        assignee: &str,
        (title, quote): (&str, &str),
        (exclude_ids, skip_quote_ids): (&[i64], &[i64]),
        window_ms: i64,
    ) -> Option<Value> {
        if agent <= 0 { return None; }
        let norm = |raw: &str| -> String {
            raw.to_ascii_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ':' | ';' | '"' | '\'' | '`' | '(' | ')' | '[' | ']'))
                .trim()
                .to_string()
        };
        let near_dup = |a: &str, b: &str| -> bool {
            if a.is_empty() || b.is_empty() { return false; }
            if a == b { return true; }
            let (sh, lg) = if a.len() <= b.len() { (a, b) } else { (b, a) };
            if sh.len() >= 16 && (lg.starts_with(sh) || lg.contains(sh)) && sh.len() * 100 >= lg.len() * 85 {
                return true;
            }
            fn toks(x: &str) -> HashSet<&str> {
                x.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2).collect()
            }
            let (ta, tb) = (toks(a), toks(b));
            if ta.len() >= 3 && tb.len() >= 3 {
                let inter = ta.intersection(&tb).count();
                let union = ta.len() + tb.len() - inter;
                if union > 0 && inter * 100 >= union * 85 {
                    return true;
                }
            }
            false
        };
        let (nt, nq) = (norm(title), norm(quote));
        if nt.is_empty() && nq.len() < 12 { return None; }
        let since = now().saturating_sub(window_ms.max(1_000));
        let rows = self.db.all(
            "select id, title, quote, status, coalesce(assignee,'agent') as assignee, coalesce(estimated_mins,0) as estimated_mins, coalesce(due_at,0) as due_at, depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id from tasks where agent_id=? and status not in ('done','dropped') and coalesce(mode,'worker') in ('checklist','external') and coalesce(assignee,'agent')=? and at>=? order by id desc limit 16",
            args!(agent, assignee, since),
        );
        for r in rows {
            let rid = r["id"].as_i64().unwrap_or(0);
            if rid <= 0 || exclude_ids.contains(&rid) { continue; }
            let (et, eq) = (norm(&s(&r["title"])), norm(&s(&r["quote"])));
            if !nt.is_empty() && near_dup(&et, &nt) {
                return Some(r);
            }
            if nq.len() >= 12 && !skip_quote_ids.contains(&rid) && near_dup(&eq, &nq) {
                return Some(r);
            }
        }
        None
    }

    pub(crate) fn note_external_active(&self, aid: i64) { if aid <= 0 || self.is_hive_managed_worker(aid) || self.is_worker_running(aid) { return; } let mut g = self.external_active.lock().unwrap(); let ts = now(); if g.len() > 256 { g.retain(|_, v| ts.saturating_sub(*v) <= 300_000); } g.insert(aid, ts); }
    pub(crate) fn trigger_worker_turn(self: &Arc<Self>, agent: i64, text: String) { self.spawn_turn(agent, text); }
    pub(crate) fn clear_external_active(&self, aid: i64) { session_leases::clear_external_active(self, aid); }
    pub(crate) fn is_external_recently_active(&self, aid: i64, window_ms: i64) -> bool { aid > 0 && self.external_active.lock().unwrap().get(&aid).is_some_and(|&ts| now().saturating_sub(ts) <= window_ms) }
    pub(crate) fn active_coordinator(&self, aid: i64) -> Option<(String, bool)> { session_leases::active_coordinator(self, aid) }
    pub(crate) fn attach_coordinator_lease(&self, row: &mut Value, aid: i64) { session_leases::attach_coordinator_lease(self, row, aid); }
    pub(crate) fn annotate_session_coordinators(&self, rows: &mut [Value]) { session_leases::annotate_session_coordinators(self, rows); }
    pub(crate) fn annotate_inspect_coordinator(&self, v: Value) -> Value { session_leases::annotate_inspect_coordinator(self, v) }

    pub fn sync_external_agent_meta(&self, aid: i64, provider: &str, model: &str, effort: &str) -> bool {
        let (prov, mdl, eff) = (short(provider.trim(), 48), short(model.trim(), 96), short(effort.trim(), 32));
        if aid <= 0 || (prov.is_empty() && mdl.is_empty() && eff.is_empty()) { return false; }
        self.note_external_active(aid);
        let Some(a) = self.db.get("select coalesce(model,'') as model, coalesce(effort,'') as effort from agents where id=?", args!(aid)) else { return false; };
        let (cur_m, cur_e) = (s(&a["model"]), s(&a["effort"]));
        let (next_m, next_e) = (if mdl.is_empty() { cur_m.clone() } else { mdl.clone() }, if eff.is_empty() { cur_e.clone() } else { eff.clone() });
        let mut changed = false;
        if next_m != cur_m || next_e != cur_e {
            self.db.run("update agents set model=?, effort=? where id=?", args!(next_m, next_e, aid));
            changed = true;
        }
        for t in self.db.all("select id, coalesce(provider,'') as provider, coalesce(model,'') as model, coalesce(effort,'') as effort from tasks where agent_id=? and status in ('working','open','idle','needs','queued','waiting_on')", args!(aid)) {
            let (tid, tp, tm, te) = (t["id"].as_i64().unwrap_or(0), s(&t["provider"]), s(&t["model"]), s(&t["effort"]));
            let (np, nm, ne) = (if tp.trim().is_empty() && !prov.is_empty() { prov.clone() } else { tp.clone() }, if tm.trim().is_empty() && !mdl.is_empty() { mdl.clone() } else { tm.clone() }, if te.trim().is_empty() && !eff.is_empty() { eff.clone() } else { te.clone() });
            if np != tp || nm != tm || ne != te {
                self.db.run("update tasks set provider=?, model=?, effort=? where id=?", args!(np, nm, ne, tid));
                changed = true;
            }
        }
        if changed { self.bump(); }
        changed
    }
}
