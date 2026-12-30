use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub fn tick_object_triggers(self: &Arc<Self>) {
        let t_now = now();
        for o in self.db.all("select id, scope, title, when_json, check_cmd, data_json, updated from objects where status='open' and trim(check_cmd)!='' limit 20", &[]) {
            let w: Value = serde_json::from_str(&s(&o["when_json"])).unwrap_or(json!({}));
            let interval_ms = w["interval_sec"].as_i64().unwrap_or(300).clamp(30, 86_400) * 1000;
            if t_now - o["updated"].as_i64().unwrap_or(0) < interval_ms {
                continue;
            }
            let cwd = w["folder"].as_str().map(std::path::PathBuf::from).filter(|p| p.is_dir())
                .or_else(|| self.repo.clone())
                .unwrap_or_else(|| self.state.clone());
            let (oid, cmd, title) = (o["id"].as_i64().unwrap_or(0), s(&o["check_cmd"]), s(&o["title"]));
            let mut data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or(json!({}));
            match hive_protocol::rules::run_check_cmd(&cmd, &cwd, 20) {
                Ok(()) => {
                    data["last_status"] = json!("pass");
                    data["last_error"] = json!("");
                }
                Err(err) => {
                    let prev = s(&data["last_error"]);
                    let short_err = short(&err, 300);
                    data["last_status"] = json!("fail");
                    data["last_error"] = json!(short_err.clone());
                    if w["on_fail_task"].as_bool().unwrap_or(false) && prev != short_err {
                        let _ = self.start_direct_session(&json!({"node": "trigger", "prompt": format!("Watch trigger #{oid} ({title}) failed (`{cmd}`): {short_err}")}));
                    }
                }
            }
            self.db.run("update objects set data_json=?, updated=? where id=?", args!(data.to_string(), t_now, oid));
        }
    }

    pub fn parse_schedule_ms(v: &Value, now_ms: i64) -> i64 {
        if let Some(n) = v.as_i64() { return if n > 1_000_000_000_000 { n } else if n > 1_000_000_000 { n * 1000 } else { 0 }; }
        let raw = v.as_str().unwrap_or("").trim();
        if let Some(rest) = raw.strip_prefix('+') {
            let (num, unit) = rest.split_at(rest.bytes().take_while(|b| b.is_ascii_digit()).count());
            if let Ok(n) = num.parse::<i64>() {
                let m = match unit.trim().to_ascii_lowercase().as_str() { "s" | "sec" => 1_000, "m" | "min" | "" => 60_000, "h" | "hr" => 3_600_000, "d" | "day" => 86_400_000, _ => 0 };
                if m > 0 { return now_ms + n.clamp(1, 525_600) * m; }
            }
        }
        let b = raw.as_bytes();
        let (iso_full, iso_date) = (b.len() >= 16 && b[4] == b'-' && b[7] == b'-' && matches!(b[10], b'T' | b't' | b' ') && b[13] == b':', b.len() == 10 && b[4] == b'-' && b[7] == b'-');
        if iso_full || iso_date {
            let p = |r: std::ops::Range<usize>| raw.get(r).and_then(|s| s.parse::<i64>().ok());
            if let (Some(yr), Some(mo), Some(dy)) = (p(0..4), p(5..7), p(8..10)) {
                let (hr, mn) = if iso_full { match (p(11..13), p(14..16)) { (Some(h), Some(m)) => (h, m), _ => return 0 } } else { (17, 0) };
                let sc = if iso_full && b.len() >= 19 && b[16] == b':' { p(17..19).unwrap_or(0) } else { 0 };
                let (y, m) = if mo <= 2 { (yr - 1, mo + 9) } else { (yr, mo - 3) };
                let mut secs = (365 * y + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + dy - 719_469) * 86_400 + hr * 3600 + mn * 60 + sc;
                if iso_full { if let Some(tz) = raw.get(16..).and_then(|t| t.find(['+', '-']).map(|i| &t[i..])) {
                    let sgn = if tz.starts_with('-') { -1 } else { 1 };
                    if tz.len() >= 6 && tz.as_bytes()[3] == b':' {
                        secs -= sgn * (tz[1..3].parse::<i64>().unwrap_or(0) * 60 + tz[4..6].parse::<i64>().unwrap_or(0)) * 60;
                    } else if tz.len() >= 5 && tz.as_bytes()[1..5].iter().all(u8::is_ascii_digit) {
                        secs -= sgn * (tz[1..3].parse::<i64>().unwrap_or(0) * 60 + tz[3..5].parse::<i64>().unwrap_or(0)) * 60;
                    }
                } }
                return secs * 1000;
            }
        }
        0
    }

    pub fn dispatch_due_scheduled(self: &Arc<Self>) -> usize {
        let bp_global = self.backpressure_deferred();
        let ts = now();
        let due = self.db.all("select t.id, coalesce(t.project,'') as project from tasks t join requests r on r.id=t.request_id where t.status='queued' and coalesce(t.assignee,'agent')!='owner' and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) between 1 and ? order by t.id limit 8", args!(ts));
        let mut fired = 0usize;
        for row in due {
            let tid = row["id"].as_i64().unwrap_or(0);
            if bp_global && self.backpressure_deferred_for_project(&s(&row["project"])) { continue; }
            let deps = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| self.task_deps(&r)).unwrap_or_default();
            if tid <= 0 || !self.unresolved_deps(&deps).is_empty() { continue; }
            self.db.run("update tasks set status='open', progress='Scheduled time arrived — starting…', updated=? where id=? and status='queued'", args!(ts, tid));
            self.log(0, tid, 0, "hive", "Scheduled time arrived — starting task on always-on server.");
            let me = self.clone(); std::thread::spawn(move || me.start_agent(tid));
            fired += 1;
        }
        if fired > 0 { self.bump(); }
        fired
    }
}
