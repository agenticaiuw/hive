//! Retry-after, calendar reset timestamp, compact duration parsing, and reset-hint formatting.
use super::error_classify::MAX_COOLDOWN_MS;
use crate::db::now;

pub(super) fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1970..=2100).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) { return None; }
    let max_d = match m { 4 | 6 | 9 | 11 => 30, 2 => if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 }, _ => 31 };
    if d > max_d { return None; }
    let (y, doy) = (if m <= 2 { y - 1 } else { y }, (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1);
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

fn civil_year_from_epoch_ms(ms: i64) -> i64 {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mp = (5 * (doe - (365 * yoe + yoe / 4 - yoe / 100)) + 2) / 153;
    yoe + era * 400 + i64::from(mp >= 10)
}

fn parse_month_name(t: &str) -> Option<i64> {
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|&m| t == m || (t.len() > 3 && t.starts_with(m) && matches!(t, "january" | "february" | "march" | "april" | "june" | "july" | "august" | "sept" | "september" | "october" | "november" | "december"))).map(|i| i as i64 + 1)
}

fn parse_day_tok(t: &str) -> Option<(i64, bool)> {
    let (d, ord) = ["st", "nd", "rd", "th"].iter().find_map(|s| t.strip_suffix(s).map(|x| (x, true))).unwrap_or((t, false));
    ((1..=2).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit())).then(|| d.parse::<i64>().ok()).flatten().filter(|n| (1..=31).contains(n)).map(|n| (n, ord))
}

fn parse_time_hm(tokens: &[&str]) -> Option<(i64, i64)> {
    let first = *tokens.first()?;
    let (body, inline_ap) = first.strip_suffix("am").map(|b| (b, Some("am"))).or_else(|| first.strip_suffix("pm").map(|b| (b, Some("pm")))).unwrap_or((first.trim_end_matches('z'), None));
    let ap = inline_ap.or_else(|| tokens.get(1).copied().filter(|&n| matches!(n, "am" | "pm")));
    let (mut h, m) = if let Some((hs, rest)) = body.split_once(':') {
        let ms = rest.split(':').next().unwrap_or("");
        if hs.is_empty() || ms.len() != 2 || !hs.bytes().all(|b| b.is_ascii_digit()) || !ms.bytes().all(|b| b.is_ascii_digit()) { return None; }
        (hs.parse::<i64>().ok()?, ms.parse::<i64>().ok()?)
    } else if ap.is_some() && (1..=2).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_digit()) { (body.parse::<i64>().ok()?, 0) } else { return None; };
    if !(0..=59).contains(&m) { return None; }
    match ap { Some("am") if (1..=12).contains(&h) => if h == 12 { h = 0; }, Some("pm") if (1..=12).contains(&h) => if h != 12 { h += 12; }, None if (0..=23).contains(&h) => {}, _ => return None }
    Some((h, m))
}

pub(super) fn parse_calendar_reset_ms(low: &str, now_ms: i64) -> Option<i64> {
    let raw: Vec<&str> = low.split_whitespace().collect();
    let toks: Vec<&str> = raw.iter().map(|t| t.trim_matches(|c: char| ".,;()[]{}\"'!?".contains(c))).collect();
    let cur_y = civil_year_from_epoch_ms(now_ms);
    let parse_yr = |t: &str| (t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<i64>().ok()).flatten().filter(|y| (1970..=2100).contains(y));
    let resolve = |y_opt: Option<i64>, m: i64, d: i64, hm: Option<(i64, i64)>| -> Option<i64> {
        let ((h, mn), mk) = (hm.unwrap_or((0, 0)), |yr: i64, h: i64, mn: i64| days_from_civil(yr, m, d).map(|days| (days * 86_400 + h * 3600 + mn * 60) * 1000));
        let target = if let Some(yr) = y_opt { mk(yr, h, mn)? } else { let t0 = mk(cur_y, h, mn)?; if t0 < now_ms - 86_400_000 { mk(cur_y + 1, h, mn)? } else { t0 } };
        (target > now_ms).then(|| (target - now_ms).clamp(60_000, MAX_COOLDOWN_MS))
    };
    for i in 0..toks.len() {
        let (t, cue) = (toks[i], i > 0 && matches!(toks[i - 1], "at" | "on" | "until" | "after" | "before" | "resets" | "by"));
        if t.len() >= 10 && t.as_bytes().get(4) == Some(&b'-') && t.as_bytes().get(7) == Some(&b'-') {
            if let (Ok(y), Ok(m), Ok(d)) = (t[0..4].parse::<i64>(), t[5..7].parse::<i64>(), t[8..10].parse::<i64>()) {
                let hm = t.get(10..).and_then(|r| r.strip_prefix('t')).and_then(|x| parse_time_hm(&[x])).or_else(|| parse_time_hm(&toks[i + 1..]));
                if let Some(dur) = resolve(Some(y), m, d, hm) { return Some(dur); }
            }
        }
        let pair = parse_month_name(t).and_then(|m| toks.get(i + 1).and_then(|x| parse_day_tok(x)).map(|(d, ord)| (m, d, ord, raw.get(i + 1).is_some_and(|rt| rt.contains(',')) || (t != "may" && cue))))
            .or_else(|| parse_day_tok(t).and_then(|(d, ord)| toks.get(i + 1).and_then(|x| parse_month_name(x)).map(|m| (m, d, ord, cue))));
        if let Some((m, d, ord, cue_ok)) = pair {
            let y = toks.get(i + 2).and_then(|x| parse_yr(x));
            let hm = parse_time_hm(&toks[if y.is_some() { i + 3 } else { i + 2 }..]);
            if y.is_some() || ord || hm.is_some() || cue_ok {
                if let Some(dur) = resolve(y, m, d, hm) { return Some(dur); }
            }
        }
    }
    None
}

fn parse_compact_hms_ms(low: &str) -> Option<i64> {
    // Matches strings like "143h10m51s", "2h30m", "45m12s", "24h"
    let bytes = low.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut total_ms = 0i64;
            let mut matched = false;
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                let d_start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() { j += 1; }
                let Ok(n) = low[d_start..j].parse::<i64>() else { break; };
                if j >= bytes.len() { break; }
                let unit = bytes[j] as char;
                let mult = match unit {
                    'd' => 86_400_000i64,
                    'h' => 3_600_000,
                    'm' => 60_000,
                    's' => 1_000,
                    _ => 0,
                };
                if mult == 0 { break; }
                // Avoid matching words like "10mb" or "5ms" or "3d" inside model names unless followed by delimiter or digit.
                let next_ok = j + 1 >= bytes.len()
                    || !bytes[j + 1].is_ascii_alphabetic()
                    || matches!(bytes[j + 1] as char, 'h' | 'm' | 's');
                if !next_ok || (unit == 'd' && j + 1 < bytes.len() && bytes[j + 1].is_ascii_alphabetic()) {
                    break;
                }
                total_ms = total_ms.saturating_add(n.saturating_mul(mult));
                matched = true;
                j += 1;
            }
            if matched && total_ms > 0 {
                // Ensure preceding char wasn't alphanumeric (avoid "gpt4h" or hex).
                let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
                if prev_ok { return Some(total_ms.clamp(60_000, MAX_COOLDOWN_MS)); }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

pub fn parse_retry_after_ms_at(low: &str, now_ms: i64) -> Option<i64> {
    if let Some(ms) = parse_calendar_reset_ms(low, now_ms) { return Some(ms); }
    if let Some(ms) = parse_compact_hms_ms(low) { return Some(ms); }
    for unit in [("day", 86_400_000i64), ("hour", 3_600_000i64), ("hr", 3_600_000), ("min", 60_000), ("sec", 1_000)] {
        if let Some(pos) = low.find(unit.0) {
            let num: String = low[..pos].chars().rev().skip_while(|c| c.is_whitespace()).take_while(|c| c.is_ascii_digit()).collect::<String>().chars().rev().collect();
            if let Ok(n) = num.parse::<i64>() { if n > 0 { return Some((n * unit.1).clamp(60_000, MAX_COOLDOWN_MS)); } }
        }
    }
    None
}

pub fn parse_retry_after_until_ms(low: &str, now_ms: i64) -> Option<i64> {
    parse_retry_after_ms_at(low, now_ms).map(|dur| now_ms.saturating_add(dur))
}

pub(super) fn parse_retry_after_ms(low: &str) -> Option<i64> { parse_retry_after_ms_at(low, now()) }

pub fn format_reset_duration(rem_ms: i64) -> String {
    if rem_ms <= 0 {
        return String::new();
    }
    let mins = (rem_ms + 59_999) / 60_000;
    if mins < 60 {
        format!("{mins}m")
    } else if mins < 48 * 60 {
        let hrs = mins / 60;
        let rm = mins % 60;
        if rm >= 10 { format!("{hrs}h{rm}m") } else { format!("{hrs}h") }
    } else {
        let days = (mins + 720) / 1440;
        format!("{days}d")
    }
}
