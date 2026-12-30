use std::path::{Path, PathBuf};
const MAX_CONFIG_BYTES: u64 = 128 * 1024;
const ROUTE_KEYS: &[&str] = &["route", "routes", "custom_domain", "zone_name"];
struct WranglerConfig { name: Option<String>, has_route_binding: bool }

fn flag_values<'a>(args: &'a [String], names: &[&str]) -> Vec<&'a str> {
    let (mut out, mut i) = (Vec::new(), 0usize);
    while i < args.len() && args[i] != "--" {
        let (a, low) = (args[i].as_str(), args[i].to_ascii_lowercase());
        for &n in names { if low == n { if let Some(v) = args.get(i + 1) { out.push(v.as_str()); i += 1; } break; } else if low.strip_prefix(n).is_some_and(|r| r.starts_with('=')) { out.push(&a[n.len() + 1..]); break; } }
        i += 1;
    }
    out
}
fn resolve_config_path(raw: &str, base_cwd: Option<&Path>) -> Option<PathBuf> {
    let s = raw.trim().trim_matches(&['"', '\''][..]);
    if s.is_empty() || s.contains("$(") || s.contains('`') || s.contains('$') { return None; }
    if let Some(rest) = s.strip_prefix("~/") { let h = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok()?; return (!h.trim().is_empty()).then(|| PathBuf::from(h.trim()).join(rest)); }
    let p = Path::new(s); Some(if p.is_absolute() { p.to_path_buf() } else if let Some(b) = base_cwd { b.join(p) } else { p.to_path_buf() })
}
fn strip_jsonc(raw: &str) -> Option<String> {
    let (b, mut nc, mut i, mut s, mut e) = (raw.as_bytes(), String::with_capacity(raw.len()), 0usize, false, false);
    while i < b.len() {
        let ch = raw[i..].chars().next()?;
        if s { nc.push(ch); if e { e = false; } else if ch == '\\' { e = true; } else if ch == '"' { s = false; } i += ch.len_utf8(); continue; }
        if ch == '"' { s = true; nc.push('"'); i += 1; continue; }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') { i += 2; while i < b.len() && b[i] != b'\n' { i += 1; } continue; }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') { i += 2; let mut ok = false; while i + 1 < b.len() { if b[i] == b'*' && b[i + 1] == b'/' { i += 2; ok = true; break; } i += 1; } if !ok { return None; } continue; }
        nc.push(ch); i += ch.len_utf8();
    }
    if s { return None; }
    let (nb, mut out, mut k) = (nc.as_bytes(), String::with_capacity(nc.len()), 0usize);
    while k < nb.len() {
        let ch = nc[k..].chars().next()?;
        if s { out.push(ch); if e { e = false; } else if ch == '\\' { e = true; } else if ch == '"' { s = false; } k += ch.len_utf8(); continue; }
        if ch == '"' { s = true; out.push('"'); k += 1; continue; }
        if ch == ',' { let mut j = k + 1; while j < nb.len() && nb[j].is_ascii_whitespace() { j += 1; } if j < nb.len() && matches!(nb[j], b'}' | b']') { k += 1; continue; } }
        out.push(ch); k += ch.len_utf8();
    }
    Some(out)
}
fn json_has_route_key(v: &serde_json::Value) -> bool { match v { serde_json::Value::Object(m) => m.iter().any(|(k, c)| ROUTE_KEYS.contains(&k.trim().to_ascii_lowercase().as_str()) || json_has_route_key(c)), serde_json::Value::Array(a) => a.iter().any(json_has_route_key), _ => false } }
fn parse_jsonc_config(raw: &str) -> Option<WranglerConfig> { let val: serde_json::Value = serde_json::from_str(&strip_jsonc(raw)?).ok()?; Some(WranglerConfig { name: val.as_object()?.get("name").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()), has_route_binding: json_has_route_key(&val) }) }
fn parse_toml_string(s: &str, i: &mut usize) -> Option<String> {
    let q = *s.as_bytes().get(*i)?; if q != b'"' && q != b'\'' { return None; } *i += 1; let (mut out, mut esc) = (String::new(), false);
    while *i < s.len() { let ch = s[*i..].chars().next()?; *i += ch.len_utf8(); if q == b'"' { if esc { out.push(ch); esc = false; continue; } else if ch == '\\' { esc = true; continue; } else if ch == '"' { return Some(out); } } else if ch == '\'' { return Some(out); } else if ch == '\n' { return None; } out.push(ch); }
    None
}
fn skip_toml_str(s: &str, i: &mut usize) -> bool {
    for (d, basic) in [("\"\"\"", true), ("'''", false)] { if s[*i..].starts_with(d) { *i += 3; let mut esc = false; while *i < s.len() { if (!basic || !esc) && s[*i..].starts_with(d) { *i += 3; return true; } let ch = s[*i..].chars().next().unwrap(); *i += ch.len_utf8(); if basic { esc = !esc && ch == '\\'; } } return false; } }
    parse_toml_string(s, i).is_some()
}
fn parse_toml_key(s: &str, i: &mut usize) -> Option<Vec<String>> {
    let (b, mut segs) = (s.as_bytes(), Vec::new());
    loop {
        while *i < b.len() && matches!(b[*i], b' ' | b'\t') { *i += 1; }
        let seg = match b.get(*i).copied()? { b'"' | b'\'' => parse_toml_string(s, i)?, _ => { let st = *i; while *i < b.len() && (b[*i].is_ascii_alphanumeric() || matches!(b[*i], b'_' | b'-')) { *i += 1; } if *i == st { return None; } s[st..*i].to_string() } };
        segs.push(seg.trim().to_ascii_lowercase()); while *i < b.len() && matches!(b[*i], b' ' | b'\t') { *i += 1; }
        if b.get(*i) == Some(&b'.') { *i += 1; } else { break; }
    }
    Some(segs)
}
fn skip_toml_eol(b: &[u8], i: &mut usize) -> bool { while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r') { *i += 1; } if *i < b.len() && b[*i] == b'#' { while *i < b.len() && b[*i] != b'\n' { *i += 1; } } *i >= b.len() || b[*i] == b'\n' }
fn parse_toml_config(raw: &str) -> Option<WranglerConfig> {
    let (b, mut i, mut in_root, mut at_stmt, mut stack, mut name, mut has_route) = (raw.as_bytes(), 0usize, true, true, Vec::<u8>::new(), None::<String>, false);
    while i < b.len() {
        let c = b[i];
        if at_stmt {
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n') { i += 1; continue; }
            if c == b'#' { while i < b.len() && b[i] != b'\n' { i += 1; } continue; }
            if stack.last() == Some(&b'{') && c == b'}' { stack.pop(); i += 1; at_stmt = false; continue; }
            if stack.is_empty() && c == b'[' { in_root = false; let arr = b.get(i + 1) == Some(&b'['); i += if arr { 2 } else { 1 }; let segs = parse_toml_key(raw, &mut i)?; if segs.iter().any(|k| ROUTE_KEYS.contains(&k.as_str())) { has_route = true; } while i < b.len() && matches!(b[i], b' ' | b'\t') { i += 1; } let cl = if arr { "]]" } else { "]" }; if !raw[i..].starts_with(cl) { return None; } i += cl.len(); if !skip_toml_eol(b, &mut i) { return None; } continue; }
            if stack.is_empty() || stack.last() == Some(&b'{') { let segs = parse_toml_key(raw, &mut i)?; if b.get(i) != Some(&b'=') { return None; } i += 1; if segs.iter().any(|k| ROUTE_KEYS.contains(&k.as_str())) { has_route = true; } while i < b.len() && matches!(b[i], b' ' | b'\t') { i += 1; } if in_root && stack.is_empty() && segs.len() == 1 && segs[0] == "name" { if name.is_some() { return None; } let val = parse_toml_string(raw, &mut i)?; if !skip_toml_eol(b, &mut i) { return None; } else if !val.trim().is_empty() { name = Some(val.trim().to_string()); } continue; } at_stmt = false; continue; }
        }
        match c { b'#' => while i < b.len() && b[i] != b'\n' { i += 1; }, b'"' | b'\'' => if !skip_toml_str(raw, &mut i) { return None; }, b'[' => { stack.push(b'['); i += 1; }, b'{' => { stack.push(b'{'); i += 1; at_stmt = true; }, b']' => { if stack.pop() != Some(b'[') { return None; } i += 1; }, b'}' => { if stack.pop() != Some(b'{') { return None; } i += 1; at_stmt = false; }, b',' => { i += 1; if stack.last() == Some(&b'{') { at_stmt = true; } }, b'\n' => { i += 1; if stack.is_empty() { at_stmt = true; } }, _ => i += raw[i..].chars().next()?.len_utf8() }
    }
    stack.is_empty().then_some(WranglerConfig { name, has_route_binding: has_route })
}
fn inspect_wrangler_config(path: &Path) -> Option<WranglerConfig> {
    if !std::fs::metadata(path).ok().is_some_and(|m| m.is_file() && m.len() <= MAX_CONFIG_BYTES) { return None; }
    let raw = std::fs::read_to_string(path).ok()?; let body = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() { Some("json" | "jsonc") => parse_jsonc_config(body), Some("toml") => parse_toml_config(body), _ => if strip_jsonc(body).is_some_and(|s| s.trim_start().starts_with('{')) { parse_jsonc_config(body) } else { parse_toml_config(body) } }
}
pub(super) fn is_non_prod_wrangler_target(args: &[String], cwd: Option<&str>, allow_local_cfg: bool) -> bool {
    if super::guards::has_flag(args, &["--route", "--routes"]) || super::guards::flag_value(args, &["--route", "--routes"]).is_some() { return false; }
    let cli_name = super::guards::flag_value(args, &["--name"]);
    if let Some(env_val) = super::guards::flag_value(args, &["--env", "-e"]) { return super::guards::is_non_prod_name(env_val) && cli_name.is_none_or(super::guards::is_non_prod_name); }
    let base = cwd.map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from); let eff = match super::guards::flag_value(args, &["--cwd"]) { Some(w) if !w.trim().is_empty() => resolve_config_path(w, base.as_deref()), _ => base };
    let cfgs = flag_values(args, &["--config", "-c"]);
    if !cfgs.is_empty() { return allow_local_cfg && cfgs.into_iter().all(|r| resolve_config_path(r, eff.as_deref()).and_then(|p| inspect_wrangler_config(&p)).is_some_and(|c| !c.has_route_binding && cli_name.or(c.name.as_deref()).is_some_and(super::guards::is_non_prod_name))); }
    if let Some(nv) = cli_name { if !allow_local_cfg || !super::guards::is_non_prod_name(nv) { return false; } else if let Some(d) = eff.as_deref() { for f in ["wrangler.toml", "wrangler.jsonc", "wrangler.json"] { let p = d.join(f); if p.exists() { return inspect_wrangler_config(&p).is_some_and(|c| !c.has_route_binding); } } } return true; }
    false
}
