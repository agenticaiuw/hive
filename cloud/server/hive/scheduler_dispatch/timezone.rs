use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

impl Hive {
    pub fn owner_timezone_info(&self) -> Option<(String, i32, String)> {
        let raw = self.db.get("select data_json from objects where kind='hive_config' and scope='owner_tz' and status!='deleted' order by id desc limit 1", &[]).map(|r| s(&r["data_json"]))?;
        let v: Value = serde_json::from_str(&raw).ok()?;
        let off = v["owner_tz_offset_mins"].as_i64().and_then(|n| i32::try_from(n).ok()).filter(|n| (-720..=840).contains(n))?;
        let iana = s(&v["owner_tz_iana"]).trim().to_string();
        Some((iana.clone(), off, format_tz_label(&iana, off)))
    }

    pub(crate) fn sync_owner_timezone(&self, raw_iana: Option<&str>, raw_offset: Option<&str>) -> bool {
        let (ri, ro) = (raw_iana.map(str::trim).filter(|v| !v.is_empty()), raw_offset.map(str::trim).filter(|v| !v.is_empty()));
        if ri.is_none() && ro.is_none() { return false; }
        let iana = match ri { Some(v) => match validate_iana_tz(v) { Some(ok) => Some(ok), None => return false }, None => None };
        let off = match ro {
            Some(v) => match parse_tz_offset_mins(v) { Some(ok) => ok, None => return false },
            None => match iana.as_deref() { Some(t) if matches!(t.to_ascii_uppercase().as_str(), "UTC" | "GMT" | "ETC/UTC" | "ETC/GMT") => 0, _ => return false },
        };
        let ex = self.db.get("select id, data_json from objects where kind='hive_config' and scope='owner_tz' and status!='deleted' order by id desc limit 1", &[]);
        let prev = ex.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).and_then(|v| Some((s(&v["owner_tz_iana"]), i32::try_from(v["owner_tz_offset_mins"].as_i64()?).ok()?)));
        let next_iana = match iana { Some(tz) => tz, None => match &prev { Some((pi, po)) if *po == off => pi.clone(), _ => String::new() } };
        if prev.as_ref().is_some_and(|(pi, po)| *pi == next_iana && *po == off) { return false; }
        let (ts, data) = (now(), json!({"owner_tz_iana": next_iana, "owner_tz_offset_mins": off, "owner_tz_updated_at": now()}).to_string());
        if let Some(id) = ex.and_then(|r| r["id"].as_i64()).filter(|&n| n > 0) { self.db.run("update objects set data_json=?, updated=? where id=?", args!(data, ts, id)); }
        else { self.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_config','owner_tz','open','Owner Device Timezone',?,?,?)", args!(data, ts, ts)); }
        self.bump(); true
    }

    pub(crate) fn owner_device_clock_line(&self) -> Option<String> { let (iana, off, _) = self.owner_timezone_info()?; Some(super::format_owner_device_clock_at(&iana, off, now())) }

    pub(crate) fn has_active_schema_eval_rule(&self, fn_name: &str) -> bool {
        self.db.get("select 1 from rules where active=1 and lower(coalesce(verifier_kind,''))='schema_eval' and instr(coalesce(verifier_config,''), ?)>0 limit 1", args!(fn_name)).is_some()
            || self.db.all("select text from rules where active=1 and trim(coalesce(verifier_kind,''))=''", &[]).into_iter().any(|r| hive_protocol::rules::verifiers::compile_verifier_for_rule(&s(&r["text"])).is_some_and(|(k, c)| k == "schema_eval" && c["fn"].as_str() == Some(fn_name)))
    }

    pub(crate) fn check_raw_utc_rule(&self, text: &str) -> Result<(), String> {
        if text.trim().is_empty() { return Ok(()); }
        let tz = self.owner_timezone_info();
        let default_on = tz.as_ref().is_some_and(|(_, o, _)| *o != 0) && crate::hive::settings_catalog::local_timezone_timestamps_enabled(self);
        if !default_on && !self.has_active_schema_eval_rule("check_raw_utc_timestamps") { return Ok(()); }
        let (lbl, off) = tz.as_ref().map_or((None, None), |(_, o, l)| (Some(l.as_str()), Some(*o)));
        hive_protocol::rules::verifiers::eval_schema_check("check_raw_utc_timestamps", text, lbl, off).map_or(Ok(()), Err)
    }
}

fn validate_iana_tz(raw: &str) -> Option<String> { let t = raw.trim(); (!t.is_empty() && t.len() <= 64 && !t.contains("..") && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'/' | b'+' | b'-' | b'.'))).then(|| t.to_string()) }
fn parse_tz_offset_mins(raw: &str) -> Option<i32> { raw.trim().parse::<i32>().ok().filter(|v| (-720..=840).contains(v)) }
fn format_utc_offset(off: i32) -> String { if off == 0 { "UTC".into() } else { let (sg, a) = (if off > 0 { '+' } else { '-' }, off.unsigned_abs()); if a % 60 == 0 { format!("UTC{sg}{}", a / 60) } else { format!("UTC{sg}{}:{:02}", a / 60, a % 60) } } }
fn format_tz_label(iana: &str, off: i32) -> String { let (o, tz) = (format_utc_offset(off), iana.trim()); if tz.is_empty() || tz.eq_ignore_ascii_case(&o) { o } else { format!("{tz} ({o})") } }
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468; let era = if z >= 0 { z } else { z - 146_096 } / 146_097; let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe as i64 + era * 400 + i64::from(m <= 2), m as u32, d as u32)
}

pub(crate) fn format_owner_device_clock_at(iana: &str, off: i32, now_ms: i64) -> String {
    let secs = now_ms.div_euclid(1000) + i64::from(off) * 60;
    let ((y, mo, d), sod) = (civil_from_days(secs.div_euclid(86_400)), secs.rem_euclid(86_400));
    let (hh, mm, o, tz) = (sod / 3600, (sod % 3600) / 60, format_utc_offset(off), iana.trim());
    if tz.is_empty() || tz.eq_ignore_ascii_case(&o) { format!("Owner device time: {y:04}-{mo:02}-{d:02} {hh:02}:{mm:02} {o}") } else { format!("Owner device time: {y:04}-{mo:02}-{d:02} {hh:02}:{mm:02} {o} ({tz})") }
}
