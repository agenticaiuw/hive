use super::{canonical_folder, folder_matches, now, objects, rules_ops, Db};
use serde_json::{json, Value};

impl Db {
    pub fn prune_ephemeral(&self) -> (usize, usize) {
        let ts = now();
        let pause = || if !self.readers.is_empty() { std::thread::sleep(std::time::Duration::from_millis(2)); };
        let batch = |sel: &str, cutoff: i64, chunk_sz: usize, sql: &str| -> usize {
            let ids: Vec<i64> = self.all(sel, crate::args!(cutoff)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
            let mut n = 0;
            for ch in ids.chunks(chunk_sz) {
                let in_list = ch.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                { n += self.write.lock().unwrap().execute(&sql.replace("in ({})", &format!("in ({in_list})")), []).unwrap_or(0); }
                pause();
            }
            n
        };
        batch("select id from calls where at<=? and status not in ('queued','sent','running') and length(coalesce(args,''))>65536 order by id asc limit 500", ts, 100, "update calls set args='{}' where id in ({}) and status not in ('queued','sent','running')");
        batch("select id from calls where at<? and status='sent' and length(coalesce(args,''))>65536 order by id asc limit 500", ts - 300_000, 100, "update calls set args='{}' where id in ({}) and status='sent'");
        let calls_del = batch("select id from calls where at<? and status not in ('queued','running') order by id asc limit 10000", ts - 21_600_000, 250, "delete from calls where id in ({}) and status not in ('queued','running')");
        batch("select id from calls where at<? and status not in ('queued','sent','running') and length(coalesce(result,''))>16384 order by id asc limit 500", ts - 900_000, 100, "update calls set result=substr(result,1,1024)||'...[pruned]' where id in ({})");
        batch("select id from log where who in ('tool-item','command') and at<? and length(text)>2048 order by id asc limit 2000", ts - 6 * 3_600_000, 100, "update log set text=substr(text,1,1024)||'...[pruned]' where id in ({})");
        batch("select id from log where who in ('session input','model input','orchestrator input','tool result','jit','context') and at<? and length(text)>16384 order by id asc limit 2000", ts - 6 * 3_600_000, 100, "update log set text=substr(text,1,4096)||'...[pruned]' where id in ({})");
        let logs_del = batch("select id from log where who in ('tool-item','orchestrator input','command','tool result','session input','model input','context','jit','influence') and at<? order by id asc limit 25000", ts - 2 * 86_400_000, 500, "delete from log where id in ({})");
        let mut rem = {
            let c = self.write.lock().unwrap();
            let _ = c.execute_batch("pragma wal_checkpoint(PASSIVE); pragma busy_timeout=50;");
            let _ = c.query_row("pragma wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0));
            let _ = c.execute_batch("pragma busy_timeout=10000;");
            let fl: i64 = c.query_row("pragma freelist_count", [], |r| r.get(0)).unwrap_or(0);
            if fl > 10_000 { 8000 } else if fl > 1_000 { 2000 } else if fl > 0 { 200 } else { 0 }
        };
        while rem > 0 {
            let step = rem.min(256); rem -= step;
            { let _ = self.write.lock().unwrap().execute_batch(&format!("pragma incremental_vacuum({step});")); }
            pause();
        }
        (calls_del, logs_del)
    }
}

pub fn scope_applies(scope: &str, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> bool {
    let Some((kind, val)) = scope.split_once(':') else { return scope.is_empty() };
    let val = val.trim();
    match kind {
        "project" => !project.is_empty() && project.eq_ignore_ascii_case(val),
        "node" => nodes.iter().any(|n| n == val),
        "site" => {
            let (s, v) = (site.trim_start_matches("www."), val.trim_start_matches("www."));
            !s.is_empty() && (s == v || s.ends_with(&format!(".{v}")) || s.starts_with(v))
        }
        "app" => !app.is_empty() && app.eq_ignore_ascii_case(val),
        "folder" => folder_matches(folder, val),
        _ => false,
    }
}

pub fn project_paths(db: &Db) -> Vec<(String, String)> {
    db.all("select slug, path from projects where trim(coalesce(path,''))!=''", &[])
        .into_iter()
        .map(|r| (hive_protocol::str_val(&r["slug"]), hive_protocol::str_val(&r["path"])))
        .collect()
}

pub fn consolidate_rules(db: &Db, b: &Value) -> Value {
    use hive_protocol::str_val as s;
    use hive_rules::canonical_scope_with_projects;
    let mut projects_cleaned = 0usize;
    if let Some(map) = b["project_paths"].as_object() {
        for (slug, path_v) in map {
            let p = canonical_folder(&s(path_v));
            if !slug.trim().is_empty() && !p.is_empty() {
                db.run(
                    "insert into projects(slug,title,summary,default_nodes,status,path,updated) values(?,?,'','[]','active',?,?) on conflict(slug) do update set path=excluded.path, updated=excluded.updated",
                    crate::args!(slug.trim(), slug.trim(), p, now()),
                );
            }
        }
    }
    for row in db.all("select slug, coalesce(path,'') as path from projects", &[]) {
        let (sl, p) = (s(&row["slug"]), s(&row["path"]));
        let is_junk = sl.starts_with('/') || sl.contains("scratch") || sl.contains("/tmp/") || sl.contains("/.");
        if is_junk {
            db.run("delete from projects where slug=?", crate::args!(sl));
            projects_cleaned += 1;
        } else if p.trim().is_empty() {
            let key: String = sl.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
            let has_named = project_paths(db).iter().any(|(os, _)| os != &sl && os.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect::<String>() == key);
            if has_named {
                db.run("delete from projects where slug=?", crate::args!(sl));
                projects_cleaned += 1;
            }
        }
    }
    let projs = project_paths(db);
    let aliases: Vec<(String, String)> = b["aliases"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), s(v))).collect();
    let mut rescoped = 0usize;
    for r in db.all("select id, scope from rules where active=1 order by id", &[]) {
        let (id, old) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]));
        if let Ok(new_sc) = canonical_scope_with_projects(&old, &projs, &aliases) {
            if new_sc != old {
                db.run("update rules set scope=? where id=?", crate::args!(new_sc, id));
                rescoped += 1;
            }
        }
    }
    let mut deduped = 0usize;
    let mut kept: Vec<Value> = Vec::new();
    for r in db.all("select id, text, scope, coalesce(code,'') as code, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, coalesce(hits,0) as hits from rules where active=1 order by id", &[]) {
        if !s(&r["code"]).trim().is_empty() { continue; }
        let (sc, txt) = (s(&r["scope"]), s(&r["text"]));
        if let Some(ex) = kept.iter_mut().find(|k| s(&k["scope"]).eq_ignore_ascii_case(&sc) && rules_ops::is_duplicate_rule(&s(&k["text"]), &txt)) {
            let score = |x: &Value| -> (i64, i64, usize) {
                ((!s(&x["check_cmd"]).trim().is_empty() as i64) * 4 + (!s(&x["when_json"]).trim().is_empty() as i64) * 2, x["hits"].as_i64().unwrap_or(0), s(&x["text"]).len())
            };
            let win_is_new = score(&r) > score(ex);
            let (win, lose) = if win_is_new { (&r, &*ex) } else { (&*ex, &r) };
            let (wid, lid) = (win["id"].as_i64().unwrap_or(0), lose["id"].as_i64().unwrap_or(0));
            let hits = win["hits"].as_i64().unwrap_or(0) + lose["hits"].as_i64().unwrap_or(0);
            let chk = if s(&win["check_cmd"]).trim().is_empty() { s(&lose["check_cmd"]) } else { s(&win["check_cmd"]) };
            let wj = if s(&win["when_json"]).trim().is_empty() { s(&lose["when_json"]) } else { s(&win["when_json"]) };
            db.run("update rules set hits=?, check_cmd=?, when_json=? where id=?", crate::args!(hits, chk, wj, wid));
            db.run("update rules set active=0, status='archived', archived_at=?, superseded_by=? where id=?", crate::args!(now(), wid, lid));
            if win_is_new { *ex = r; }
            ex["hits"] = json!(hits);
            ex["check_cmd"] = json!(chk);
            ex["when_json"] = json!(wj);
            deduped += 1;
        } else {
            kept.push(r);
        }
    }
    if rescoped + deduped + projects_cleaned > 0 { if deduped > 0 { objects::prune_stale_decisions_db(db); } db.bump(); }
    json!({"ok": true, "rescoped": rescoped, "deduped": deduped, "projects_cleaned": projects_cleaned})
}
