//! Cached browser and macOS UI element index for approval context and file-input guards.
use super::super::Hive;
use crate::args;
use hive_protocol::{short, str_val as s};
use serde_json::Value;
use std::collections::HashMap;

pub(super) type CachedTab = (String, String, HashMap<i64, (String, String)>);

impl Hive {
    pub(super) fn cached_browser_tab(&self, br: &str, tab: i64) -> Option<CachedTab> {
        if tab <= 0 {
            return None;
        }
        let g = self.ui_elements.lock().unwrap();
        let key = format!("browser:{}:{tab}", br.trim());
        g.get(&key)
            .or_else(|| {
                g.iter()
                    .find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}")))
                    .map(|(_, v)| v)
            })
            .cloned()
    }

    pub(in crate::hive) fn cache_ui_elements(&self, name: &str, a: &Value, output: &str) {
        if name == "browser_read" {
            let tab = a["tab"].as_i64().unwrap_or(0);
            if tab <= 0 {
                return;
            }
            let url = output
                .lines()
                .nth(1)
                .map(str::trim)
                .filter(|l| l.starts_with("http"))
                .unwrap_or("")
                .to_string();
            let mut map = HashMap::new();
            let mut body_lines: Vec<&str> = Vec::new();
            let mut in_els = false;
            for (idx, line) in output.lines().enumerate() {
                if line.trim() == "Elements:" {
                    in_els = true;
                    continue;
                }
                if !in_els {
                    if idx >= 2 {
                        let t = line.trim();
                        if !t.is_empty() && body_lines.len() < 40 {
                            body_lines.push(t);
                        }
                    }
                    continue;
                }
                if let Some((i, role, label)) = Self::parse_indexed_ui_line(line) {
                    map.insert(i, (role, label));
                }
            }
            let excerpt = short(&body_lines.join("\n"), 1200);
            let key = format!("browser:{}:{tab}", s(&a["browser"]).trim());
            let mut g = self.ui_elements.lock().unwrap();
            if g.len() > 64 {
                g.clear();
            }
            g.insert(key, (url, excerpt, map));
        } else if name == "browser_type" {
            let (tab, el_i, text) = (
                a["tab"].as_i64().unwrap_or(0),
                a["i"].as_i64().unwrap_or(0),
                s(&a["text"]),
            );
            if tab <= 0 || el_i <= 0 || text.trim().is_empty() {
                return;
            }
            let br = s(&a["browser"]).trim().to_string();
            let mut g = self.ui_elements.lock().unwrap();
            let bkey = format!("browser:{br}:{tab}");
            let lbl = g
                .get(&bkey)
                .or_else(|| {
                    g.iter()
                        .find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}")))
                        .map(|(_, v)| v)
                })
                .and_then(|(_, _, els)| els.get(&el_i))
                .map(|(_, l)| l.clone())
                .unwrap_or_default();
            let low = lbl.to_ascii_lowercase();
            if ["password", "passcode", "secret", "cvv", "card number", "ssn"]
                .iter()
                .any(|k| low.contains(k))
            {
                return;
            }
            let tkey = format!("typed:{br}:{tab}");
            g.entry(tkey)
                .or_insert_with(|| (String::new(), String::new(), HashMap::new()))
                .2
                .insert(el_i, (lbl, short(text.trim(), 4000)));
        } else if name == "mac_input" && s(&a["action"]).trim() == "read" {
            let app = s(&a["app"]).trim().to_string();
            if app.is_empty() {
                return;
            }
            let ctx = output.lines().next().map(str::trim).unwrap_or(&app).to_string();
            let mut map = HashMap::new();
            let mut text_lines: Vec<String> = Vec::new();
            for line in output.lines().skip(1) {
                if let Some((i, role, label)) = Self::parse_indexed_ui_line(line) {
                    if matches!(role.as_str(), "textArea" | "textField" | "staticText")
                        && label.len() >= 12
                        && text_lines.len() < 12
                    {
                        text_lines.push(label.clone());
                    }
                    map.insert(i, (role, label));
                }
            }
            let excerpt = short(&text_lines.join("\n"), 1200);
            let key = format!("mac:{}", app.to_ascii_lowercase());
            let mut g = self.ui_elements.lock().unwrap();
            if g.len() > 64 {
                g.clear();
            }
            g.insert(key, (ctx, excerpt, map));
        }
    }

    fn parse_indexed_ui_line(line: &str) -> Option<(i64, String, String)> {
        let rest = line.trim().strip_prefix('[')?;
        let close = rest.find(']')?;
        let idx: i64 = rest[..close].trim().parse().ok()?;
        let after = rest[close + 1..].trim();
        let sp = after.find(' ')?;
        let mut role = after[..sp].trim().to_string();
        let rem = after[sp + 1..].trim();
        let q_start = rem.find('"')?;
        let q_rest = &rem[q_start + 1..];
        let (mut label, mut esc, mut end_idx) = (String::new(), false, q_rest.len());
        for (byte_idx, ch) in q_rest.char_indices() {
            if esc {
                label.push(ch);
                esc = false;
                continue;
            }
            if ch == '\\' {
                esc = true;
                continue;
            }
            if ch == '"' {
                end_idx = byte_idx + 1;
                break;
            }
            label.push(ch);
        }
        if role.eq_ignore_ascii_case("input")
            && q_rest.get(end_idx..).unwrap_or("").trim().eq_ignore_ascii_case("(file)")
        {
            role = "input:file".into();
            if label.is_empty() {
                label = "(file)".into();
            }
        }
        if label.is_empty() {
            return None;
        }
        Some((idx, role, label))
    }

    pub(super) fn browser_target_app(&self, a: &Value) -> String {
        let bid = s(&a["browser"]).trim().to_string();
        let row = if !bid.is_empty() {
            self.db.get(
                "select coalesce(nullif(display_name,''), name) as n from nodes where id=?",
                args!(bid),
            )
        } else {
            self.db.get(
                "select coalesce(nullif(display_name,''), name) as n from nodes where kind='browser' order by seen desc limit 1",
                &[],
            )
        };
        let name = row.map(|r| s(&r["n"]).trim().to_string()).unwrap_or_default();
        if name.is_empty() {
            "Browser".into()
        } else {
            name
        }
    }

    pub(super) fn typed_fields_for_tab(&self, browser: &str, tab: i64) -> Vec<(String, String)> {
        if tab <= 0 {
            return vec![];
        }
        let g = self.ui_elements.lock().unwrap();
        let tkey = format!("typed:{}:{tab}", browser.trim());
        g.get(&tkey)
            .or_else(|| {
                g.iter()
                    .find(|(k, _)| k.starts_with("typed:") && k.ends_with(&format!(":{tab}")))
                    .map(|(_, v)| v)
            })
            .map(|(_, _, m)| {
                let mut kv: Vec<(i64, &(String, String))> = m.iter().map(|(&i, v)| (i, v)).collect();
                kv.sort_by_key(|(i, _)| *i);
                kv.into_iter().map(|(_, v)| v.clone()).collect()
            })
            .unwrap_or_default()
    }
}
