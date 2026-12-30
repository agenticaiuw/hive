use super::{now, Db};
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{params_from_iter, Connection};
use serde_json::{json, Map, Value};
use std::sync::atomic::Ordering;

fn to_sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(*b as i64),
        Value::Number(n) => n.as_i64().map(Sql::Integer).unwrap_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

fn from_sql(v: ValueRef) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => json!(format!("<{} bytes>", b.len())),
    }
}

impl Db {
    pub fn save_usage(&self, thread: &str, agent: i64, usage: &Value) {
        if agent <= 0 || !usage["totalTokens"].is_number() || thread.is_empty() {
            return;
        }
        let mut map = self
            .get("select usage from agents where id=?", crate::args!(agent))
            .and_then(|r| r["usage"].as_str().and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok()))
            .unwrap_or_default();
        map.insert(
            thread.into(),
            json!({
                "total": usage["totalTokens"].as_i64().unwrap_or(0),
                "input": usage["inputTokens"].as_i64().unwrap_or(0),
                "output": usage["outputTokens"].as_i64().unwrap_or(0),
                "cached": usage["cachedInputTokens"].as_i64().unwrap_or(0)
            }),
        );
        self.run("update agents set usage=? where id=?", crate::args!(Value::Object(map).to_string(), agent));
    }

    pub fn usage_for(&self, agent: i64) -> Option<Value> {
        let raw = self.get("select usage from agents where id=?", crate::args!(agent))?.get("usage")?.as_str()?.to_string();
        let map = serde_json::from_str::<Map<String, Value>>(&raw).ok()?;
        if map.is_empty() {
            return None;
        }
        let sum = |k: &str| map.values().map(|v| v[k].as_i64().unwrap_or(0)).sum::<i64>();
        Some(json!({ "total": sum("total"), "input": sum("input"), "output": sum("output"), "cached": sum("cached") }))
    }

    fn uncached_entry_tokens(v: &Value) -> i64 {
        let inp = v["input"].as_i64().unwrap_or(0);
        let out = v["output"].as_i64().unwrap_or(0);
        let cached = v["cached"].as_i64().unwrap_or(0);
        let total = v["total"].as_i64().unwrap_or(0);
        if cached > 0 && inp >= cached { (inp - cached) + out } else { total }
    }

    /// Uncached tokens spent in the agent's current active thread (never sums dead/prior threads or cached prompt tokens).
    pub fn active_thread_tokens(&self, agent: i64) -> i64 {
        let Some(row) = self.get("select thread, usage from agents where id=?", crate::args!(agent)) else { return 0 };
        let Ok(map) = serde_json::from_str::<Map<String, Value>>(row["usage"].as_str().unwrap_or("")) else { return 0 };
        if map.is_empty() { return 0; }
        let thread = row["thread"].as_str().unwrap_or("");
        if !thread.is_empty() {
            return map.get(thread).map(Self::uncached_entry_tokens).unwrap_or(0);
        }
        if map.len() == 1 { map.values().next().map(Self::uncached_entry_tokens).unwrap_or(0) } else { 0 }
    }

    fn record_slow_sql(&self, ms: u64, sql: String) {
        if let Ok(mut q) = self.slow_sql.lock() { if q.len() >= 64 { q.pop_front(); } q.push_back((now(), ms, sql)); }
    }

    pub fn slow_sql_stats(&self) -> Value {
        let ts = now();
        let (cut_15m, cut_2m) = (ts.saturating_sub(900_000), ts.saturating_sub(120_000));
        let (mut count_15m, mut max_ms_15m, mut count_2m, mut count_crit_2m, mut max_ms_2m, mut recent) = (0usize, 0u64, 0usize, 0usize, 0u64, Vec::new());
        if let Ok(q) = self.slow_sql.lock() {
            for (at, ms, sql) in q.iter().rev().filter(|(at, _, _)| *at >= cut_15m) {
                count_15m += 1; max_ms_15m = max_ms_15m.max(*ms);
                if *at >= cut_2m {
                    count_2m += 1; max_ms_2m = max_ms_2m.max(*ms);
                    if *ms >= 5000 { count_crit_2m += 1; }
                }
                if recent.len() < 12 { recent.push(json!({"at": at, "ms": ms, "sql": sql})); }
            }
        }
        json!({"count_15m": count_15m, "max_ms_15m": max_ms_15m, "count_2m": count_2m, "count_crit_2m": count_crit_2m, "max_ms_2m": max_ms_2m, "recent": recent})
    }

    pub fn all(&self, sql: &str, args: &[Value]) -> Vec<Value> {
        let t0 = std::time::Instant::now();
        let is_read = sql.trim_start().len() >= 6 && sql.trim_start()[..6].eq_ignore_ascii_case("select");
        let guard = if is_read && !self.readers.is_empty() {
            let n = self.readers.len();
            let start = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % n;
            let mut acquired = None;
            for off in 0..n {
                if let Ok(g) = self.readers[(start + off) % n].try_lock() {
                    acquired = Some(g);
                    break;
                }
            }
            acquired.unwrap_or_else(|| self.readers[start].lock().unwrap())
        } else {
            self.write.lock().unwrap()
        };
        let Ok(mut st) = guard.prepare_cached(sql).map_err(|e| eprintln!("sql {sql}: {e}")) else { return vec![] };
        let names: Vec<String> = st.column_names().map(String::from).collect();
        let out = match st.query_map(params_from_iter(args.iter().map(to_sql)), |r| {
            let mut m = Map::new();
            for (i, n) in names.iter().enumerate() {
                m.insert(n.clone(), from_sql(r.get_ref(i)?));
            }
            Ok(Value::Object(m))
        }) {
            Ok(rows) => rows.flatten().collect(),
            Err(e) => {
                eprintln!("sql {sql}: {e}");
                vec![]
            }
        };
        let ms = t0.elapsed().as_millis();
        if ms >= 1500 { let s = hive_protocol::short(sql.trim(), 160); eprintln!("slow sql ({ms}ms): {s}"); self.record_slow_sql(ms as u64, s); }
        out
    }

    pub fn get(&self, sql: &str, args: &[Value]) -> Option<Value> {
        self.all(sql, args).into_iter().next()
    }

    pub fn run(&self, sql: &str, args: &[Value]) -> i64 {
        let t0 = std::time::Instant::now();
        let c = self.write.lock().unwrap();
        let Ok(mut st) = c.prepare_cached(sql).map_err(|e| eprintln!("sql {sql}: {e}")) else { return 0 };
        let res = match st.execute(params_from_iter(args.iter().map(to_sql))) {
            Ok(_) => {
                if sql.as_bytes().windows(6).any(|w| w.eq_ignore_ascii_case(b"tokens")) {
                    self.tokens_rev.fetch_add(1, Ordering::Release);
                }
                c.last_insert_rowid()
            }
            Err(e) => {
                eprintln!("sql {sql}: {e}");
                0
            }
        };
        let ms = t0.elapsed().as_millis();
        if ms >= 1500 { let s = hive_protocol::short(sql.trim(), 160); eprintln!("slow write ({ms}ms): {s}"); self.record_slow_sql(ms as u64, format!("write: {s}")); }
        res
    }

    pub fn vacuum_into(&self, path: &std::path::Path) -> Result<(), String> {
        self.write.lock().unwrap().execute_batch(&format!("VACUUM INTO '{}'", path.to_string_lossy().replace('\'', "''"))).map_err(|e| e.to_string())
    }

    pub(crate) fn with_transaction<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
        let c = self.write.lock().unwrap();
        c.execute_batch("begin immediate").map_err(|e| format!("begin transaction failed: {e}"))?;
        match f(&c) {
            Ok(v) => { c.execute_batch("commit").map_err(|e| format!("commit failed: {e}"))?; Ok(v) }
            Err(e) => { let _ = c.execute_batch("rollback"); Err(e) }
        }
    }
}
