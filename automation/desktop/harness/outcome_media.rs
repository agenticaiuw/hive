//! Outcome image extraction, local upload rewriting, and cross-task recycled-screenshot blocking (#4746).
use hive_protocol::{canonical_folder, rules::verifiers::strip_markdown_code, write_private_atomic};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use super::mcp::Hive;

const MAX_LEDGER_ENTRIES: usize = 500;
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];

#[cfg(not(test))]
pub(crate) fn default_ledger_path() -> PathBuf { hive_protocol::conf_path("outcome-image-ledger") }
#[cfg(test)]
pub(crate) fn default_ledger_path() -> PathBuf {
    let tid = format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_alphanumeric).collect::<String>();
    std::env::temp_dir().join(format!("hive-test-img-ledger-{}-{tid}.json", std::process::id()))
}
fn ledger_lock() -> &'static Mutex<()> { static L: OnceLock<Mutex<()>> = OnceLock::new(); L.get_or_init(|| Mutex::new(())) }

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];
    let (mut h, mut msg) = ([0x6a09e667u32,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19], data.to_vec());
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&(data.len() as u64).wrapping_mul(8).to_be_bytes());
    for ch in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 { w[i] = u32::from_be_bytes([ch[i*4], ch[i*4+1], ch[i*4+2], ch[i*4+3]]); }
        for i in 16..64 { w[i] = w[i-16].wrapping_add(w[i-15].rotate_right(7)^w[i-15].rotate_right(18)^(w[i-15]>>3)).wrapping_add(w[i-7]).wrapping_add(w[i-2].rotate_right(17)^w[i-2].rotate_right(19)^(w[i-2]>>10)); }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let t1 = hh.wrapping_add(e.rotate_right(6)^e.rotate_right(11)^e.rotate_right(25)).wrapping_add((e&f)^((!e)&g)).wrapping_add(K[i]).wrapping_add(w[i]);
            let t2 = (a.rotate_right(2)^a.rotate_right(13)^a.rotate_right(22)).wrapping_add((a&b)^(a&c)^(b&c));
            hh = g; g = f; f = e; e = d.wrapping_add(t1); d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (s, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) { *s = s.wrapping_add(v); }
    }
    let mut out = String::with_capacity(64);
    for word in h { use std::fmt::Write; let _ = write!(out, "{word:08x}"); }
    out
}

fn is_win_abs_path(s: &str) -> bool { let b = s.as_bytes(); (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')) || s.starts_with("\\\\") }
fn percent_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    let hex = |c: u8| match c { b'0'..=b'9' => Some(c - b'0'), b'a'..=b'f' => Some(c - b'a' + 10), b'A'..=b'F' => Some(c - b'A' + 10), _ => None };
    while i < b.len() { if b[i] == b'%' && i + 2 < b.len() { if let (Some(h), Some(l)) = (hex(b[i+1]), hex(b[i+2])) { out.push((h << 4) | l); i += 3; continue; } } out.push(b[i]); i += 1; }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}
pub(crate) fn local_outcome_image_path(raw_url: &str) -> Option<String> {
    let raw = raw_url.trim().strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(raw_url.trim()).trim();
    let norm = |s: &str| {
        let dec = percent_decode(s); let c = dec.strip_prefix('/').filter(|r| is_win_abs_path(r)).unwrap_or(&dec);
        c.strip_prefix("~/").or_else(|| c.strip_prefix("~\\")).and_then(|r| std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok().map(|h| format!("{}/{r}", h.trim_end_matches(['/', '\\'])))).unwrap_or_else(|| c.to_string())
    };
    if let Some(q) = raw.strip_prefix("hive://file?") { let p = norm(q.split('#').next().unwrap_or(q).split('&').find_map(|kv| kv.strip_prefix("path="))?); (!p.is_empty()).then_some(p) }
    else if let Some(s) = raw.strip_prefix("hive:///") { let p = norm(&format!("/{s}")); (!p.is_empty()).then_some(p) }
    else if let Some(s) = raw.strip_prefix("file://").map(|s| s.strip_prefix("localhost").filter(|r| r.starts_with('/')).unwrap_or(s)) { let p = norm(s); (!p.is_empty()).then_some(p) }
    else if let Some(s) = raw.strip_prefix("/api/files").or_else(|| raw.strip_prefix("api/files")) {
        let dec = percent_decode(s); let c = dec.strip_prefix('/').filter(|r| is_win_abs_path(r)).unwrap_or(&dec);
        (["/Users/", "/home/", "/var/", "/tmp/", "/private/"].iter().any(|p| c.starts_with(p)) || is_win_abs_path(c)).then(|| c.to_string())
    } else if (raw.starts_with('/') && !raw.starts_with("/api/")) || raw.starts_with("~/") || is_win_abs_path(raw) { Some(norm(raw)) } else { None }
}
fn has_image_ext(s: &str) -> bool { s.split(['?', '#']).next().unwrap_or(s).trim().trim_end_matches(['"', '\'', '>']).rsplit('.').next().is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str())) }
fn is_outcome_image_file(p: &Path) -> bool { p.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str())) && p.is_file() }
pub(crate) fn default_brain_roots() -> Vec<PathBuf> { std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok().map(|h| { let b = PathBuf::from(h); vec![b.join(".gemini/antigravity/brain"), b.join(".gemini/antigravity-cli/brain")] }).unwrap_or_default() }
pub(crate) fn resolve_local_outcome_image(raw_url: &str, folder: &str, session: &str, brain_roots: &[PathBuf]) -> Option<PathBuf> {
    if let Some(lp) = local_outcome_image_path(raw_url) { let p = PathBuf::from(lp); if is_outcome_image_file(&p) { return Some(p); } }
    let raw = raw_url.trim().strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(raw_url.trim()).trim();
    let rel_raw = if let Some(s) = raw.strip_prefix("/api/files/").or_else(|| raw.strip_prefix("api/files/")) {
        let clean = percent_decode(s.split(['?', '#']).next().unwrap_or(s)).trim_start_matches('/').to_string();
        if clean.is_empty() || clean.chars().all(|c| c.is_ascii_digit()) { return None; }
        clean
    } else if raw.is_empty() || raw.starts_with('/') || raw.starts_with('#') || raw.contains("://") || raw.starts_with("mailto:") || raw.starts_with("data:") { return None; }
    else { percent_decode(raw.split(['?', '#']).next().unwrap_or(raw)).trim_start_matches("./").to_string() };
    if rel_raw.is_empty() || rel_raw.contains("..") || rel_raw.starts_with('/') || is_win_abs_path(&rel_raw) { return None; }
    let sid = session.trim().rsplit(':').next().unwrap_or("").trim();
    let mut cands = Vec::new();
    if !folder.trim().is_empty() { cands.push(PathBuf::from(folder).join(&rel_raw)); }
    if !sid.is_empty() && !sid.contains(['/', '\\', '.']) { for br in brain_roots { cands.push(br.join(sid).join("scratch").join(&rel_raw)); cands.push(br.join(sid).join(&rel_raw)); } }
    cands.push(std::env::temp_dir().join(&rel_raw));
    if let Some(hit) = cands.into_iter().find(|p| is_outcome_image_file(p)) { return Some(hit); }
    if rel_raw.contains(['/', '\\']) { for br in brain_roots { for ent in std::fs::read_dir(br).into_iter().flatten().flatten().take(128) { let b = ent.path(); for sub in [b.join("scratch").join(&rel_raw), b.join(&rel_raw)] { if is_outcome_image_file(&sub) { return Some(sub); } } } } }
    None
}
#[cfg(test)]
pub(crate) fn upload_local_outcome_images(outcome: &str, hive: Hive) -> String { upload_local_outcome_images_in(outcome, "", "", &[], hive) }
fn image_upload_cache() -> &'static Mutex<HashMap<(String, u64, u128), String>> { static C: OnceLock<Mutex<HashMap<(String, u64, u128), String>>> = OnceLock::new(); C.get_or_init(|| Mutex::new(HashMap::new())) }
pub(crate) fn upload_local_outcome_images_in(outcome: &str, folder: &str, session: &str, brain_roots: &[PathBuf], hive: Hive) -> String {
    if !outcome.contains("](") { return outcome.to_string(); }
    let (mut uploaded, b, mut out, mut pos) = (HashMap::<PathBuf, Option<String>>::new(), outcome.as_bytes(), String::with_capacity(outcome.len()), 0);
    while let Some(rel) = outcome[pos..].find('[') {
        let (open_br, mut cb, mut next_open, mut i) = (pos + rel, None, None, pos + rel + 1);
        while i < b.len() { match b[i] { b'\n' => break, b'[' => { next_open = Some(i); break; } b']' => { cb = Some(i); break; } _ => i += 1 } }
        if let Some(j) = next_open { out.push_str(&outcome[pos..j]); pos = j; continue; }
        let Some(cb) = cb else { out.push_str(&outcome[pos..open_br + 1]); pos = open_br + 1; continue; };
        if cb + 1 >= b.len() || b[cb + 1] != b'(' { out.push_str(&outcome[pos..=cb]); pos = cb + 1; continue; }
        let (url_start, mut j, mut depth, mut cp) = (cb + 2, cb + 2, 0usize, None);
        while j < b.len() { match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} } j += 1; }
        let Some(cp) = cp else { out.push_str(&outcome[pos..url_start]); pos = url_start; continue; };
        let rewritten = resolve_local_outcome_image(outcome[url_start..cp].trim(), folder, session, brain_roots).and_then(|lp| {
            let p = lp.as_path(); let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            uploaded.entry(canon.clone()).or_insert_with(|| {
                let meta = std::fs::metadata(p).ok()?;
                let ckey = (canon.to_string_lossy().into_owned(), meta.len(), meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis()));
                if let Ok(c) = image_upload_cache().lock() { if let Some(hit) = c.get(&ckey) { return Some(hit.clone()); } }
                let data = std::fs::read(p).ok().filter(|d| !d.is_empty() && d.len() <= 15 * 1024 * 1024)?;
                let safe: String = p.file_name().and_then(|n| n.to_str()).unwrap_or("image.png").chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
                let res = hive("POST", &format!("/api/files?node={}&name={safe}", crate::os::KIND), Some(&json!({"data": hive_protocol::b64::encode(&data)}))).ok()?;
                let url = res["path"].as_str().and_then(|s| s.rsplit(['/', '\\']).next()).and_then(|f| f.split_once('-')).and_then(|(n, _)| n.parse::<i64>().ok()).map(|fid| format!("/api/files/{fid}"))?;
                if let Ok(mut c) = image_upload_cache().lock() { if c.len() >= 512 { c.clear(); } c.insert(ckey, url.clone()); }
                Some(url)
            }).clone()
        });
        if let Some(api_url) = rewritten { out.push_str(&outcome[pos..url_start]); out.push_str(&api_url); out.push(')'); } else { out.push_str(&outcome[pos..=cp]); }
        pos = cp + 1;
    }
    out.push_str(&outcome[pos..]);
    out
}

#[derive(Clone, Debug)]
struct ExtractedRef { alt: String, raw_url: String, api_ref: Option<String>, local_path: Option<PathBuf>, keys: Vec<String> }
fn ledger_scope(project: &str, folder: &str) -> String {
    let p = project.trim().to_ascii_lowercase(); if !p.is_empty() { return format!("proj:{p}"); }
    let f = canonical_folder(folder).to_ascii_lowercase(); if !f.is_empty() { return format!("dir:{f}"); }
    "global".into()
}
fn api_file_token(raw_url: &str) -> Option<String> {
    let clean = raw_url.trim().strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(raw_url.trim());
    let tail = clean.strip_prefix("/api/files/").or_else(|| clean.strip_prefix("api/files/")).or_else(|| clean.find("/api/files/").map(|k| &clean[k + "/api/files/".len()..]))?;
    let dec = percent_decode(tail.split(['?', '#']).next().unwrap_or(tail)).trim().trim_start_matches('/').to_string();
    if dec.is_empty() || dec.contains("..") || dec.contains(['/', '\\']) { return None; }
    if let Ok(id) = dec.parse::<i64>() { return (id > 0).then(|| id.to_string()); }
    Some(dec.to_ascii_lowercase())
}
fn strip_md_url_title(raw: &str) -> &str {
    let t = raw.trim();
    if t.starts_with('<') { return t.split('>').next().map(|s| s.trim_start_matches('<')).unwrap_or(t).trim(); }
    for sep in [" \"", " '"] { if let Some(i) = t.rfind(sep) { let tail = t[i + 1..].trim(); if (tail.starts_with('"') && tail.ends_with('"')) || (tail.starts_with('\'') && tail.ends_with('\'')) { return t[..i].trim(); } } }
    t
}
fn extract_img_attr(tag: &str, name: &str) -> Option<String> {
    let (low, mut from) = (tag.to_ascii_lowercase(), 0usize);
    while let Some(rel) = low[from..].find(name) {
        let start = from + rel;
        if start > 0 && low.as_bytes()[start - 1].is_ascii_alphanumeric() { from = start + name.len(); continue; }
        if let Some(after_eq) = tag[start + name.len()..].trim_start().strip_prefix('=') {
            let val = after_eq.trim_start();
            return if let Some(q) = val.chars().next().filter(|&c| c == '"' || c == '\'') { val[1..].find(q).map(|e| val[1..1 + e].trim().to_string()) }
            else { Some(val.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").trim().to_string()) };
        }
        from = start + name.len();
    }
    None
}
fn extract_outcome_images(outcome: &str, scope: &str, folder: &str, session: &str, brain_roots: &[PathBuf]) -> Vec<ExtractedRef> {
    let stripped = strip_markdown_code(outcome);
    let (b, mut out, mut covered, mut pos) = (stripped.as_bytes(), Vec::new(), Vec::<(usize, usize)>::new(), 0usize);
    let mut push_ref = |alt: String, raw_url: String, is_explicit: bool| {
        let url = strip_md_url_title(&raw_url).trim().to_string();
        if url.is_empty() || url.starts_with('#') || url.starts_with("mailto:") { return; }
        let lp = resolve_local_outcome_image(&url, folder, session, brain_roots);
        let api = if lp.is_none() { api_file_token(&url) } else { None };
        if !(is_explicit || lp.is_some() || has_image_ext(&url)) { return; }
        let mut keys = Vec::new();
        if let Some(ref p) = lp { if let Ok(bytes) = std::fs::read(p) { if !bytes.is_empty() { keys.push(format!("{scope}::sha256:{}", sha256_hex(&bytes))); } } }
        else if url.to_ascii_lowercase().starts_with("data:image/") { keys.push(format!("{scope}::sha256:{}", sha256_hex(url.as_bytes()))); }
        if let Some(ref tok) = api { keys.push(format!("{scope}::file:{tok}")); }
        if keys.is_empty() { keys.push(format!("{scope}::url:{}", url.to_ascii_lowercase())); }
        out.push(ExtractedRef { alt, raw_url: url, api_ref: api, local_path: lp, keys });
    };
    while let Some(rel) = stripped[pos..].find('[') {
        let (open_br, mut cb, mut next_open, mut i) = (pos + rel, None, None, pos + rel + 1);
        while i < b.len() { match b[i] { b'\n' => break, b'[' => { next_open = Some(i); break; } b']' => { cb = Some(i); break; } _ => i += 1 } }
        if let Some(j) = next_open { pos = j; continue; }
        let Some(cb) = cb else { pos = open_br + 1; continue; };
        if cb + 1 >= b.len() || b[cb + 1] != b'(' { pos = cb + 1; continue; };
        let (url_start, mut j, mut depth, mut cp) = (cb + 2, cb + 2, 0usize, None);
        while j < b.len() { match b[j] { b'\n' => break, b'(' => depth += 1, b')' if depth == 0 => { cp = Some(j); break; } b')' => depth -= 1, _ => {} } j += 1; }
        let Some(cp) = cp else { pos = url_start; continue; };
        let is_img = open_br > 0 && b[open_br - 1] == b'!';
        covered.push((open_br.saturating_sub(usize::from(is_img)), cp + 1));
        push_ref(stripped[open_br + 1..cb].trim().to_string(), stripped[url_start..cp].to_string(), is_img);
        pos = cp + 1;
    }
    let (low, mut img_pos) = (stripped.to_ascii_lowercase(), 0usize);
    while let Some(rel) = low[img_pos..].find("<img") {
        let (start, after) = (img_pos + rel, img_pos + rel + 4);
        if low.as_bytes().get(after).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) {
            if let Some(end_rel) = stripped[after..].find('>') {
                covered.push((start, after + end_rel + 1));
                let tag = &stripped[start..after + end_rel + 1];
                if let Some(src) = extract_img_attr(tag, "src") { push_ref(extract_img_attr(tag, "alt").unwrap_or_default(), src, true); }
                img_pos = after + end_rel + 1; continue;
            }
        }
        img_pos = after;
    }
    let mut idx = 0usize;
    for tok in stripped.split_whitespace() {
        let Some(off) = stripped[idx..].find(tok) else { break; };
        let tok_start = idx + off; idx = tok_start + tok.len();
        if covered.iter().any(|&(s, e)| tok_start >= s && tok_start < e) { continue; }
        let clean = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | ';' | '.'));
        if has_image_ext(clean) && resolve_local_outcome_image(clean, folder, session, brain_roots).is_some() { push_ref(String::new(), clean.to_string(), true); }
    }
    out
}
fn has_before_after_comparison(title: &str, outcome: &str) -> bool {
    let text = format!("{title}\n{}", strip_markdown_code(outcome)).to_ascii_lowercase();
    let (mut b, mut a) = (false, false);
    for w in text.split(|c: char| !c.is_ascii_alphanumeric()) { if w == "before" { b = true; } else if w == "after" { a = true; } if b && a { return true; } }
    false
}
fn is_labeled_before(r: &ExtractedRef) -> bool {
    let name = r.local_path.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    let tail = r.raw_url.rsplit(['/', '\\', '=']).next().unwrap_or("");
    format!("{} {} {}", r.alt, tail, name).to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "before" || (w.starts_with("before") && w[6..].chars().all(|c| c.is_ascii_digit())))
}
fn recycled_error(raw_ref: &str) -> String { format!("Recycled screenshot blocked: image {raw_ref} was already used in another task's outcome. Capture a fresh screenshot specifically showing this task's changed UI state, or omit the screenshot and rely on the code diff + test output if this task has no unique visual change.") }
fn load_ledger(path: &Path) -> Vec<(String, i64, u64)> {
    let Ok(v) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).ok_or(()) else { return Vec::new(); };
    v["entries"].as_array().into_iter().flatten().filter_map(|e| Some((e["key"].as_str()?.to_string(), e["task_id"].as_i64().filter(|&n| n > 0)?, e["at"].as_u64().unwrap_or(0)))).collect()
}
pub(crate) fn record_ledger_keys(path: &Path, tid: i64, keys: &[String]) {
    if tid <= 0 || keys.is_empty() { return; }
    let _g = ledger_lock().lock().unwrap();
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut entries = load_ledger(path);
    for k in keys { entries.retain(|(ek, _, _)| ek != k); entries.push((k.clone(), tid, now_ms)); }
    let start = entries.len().saturating_sub(MAX_LEDGER_ENTRIES);
    let json_entries: Vec<Value> = entries[start..].iter().map(|(k, id, at)| json!({"key": k, "task_id": id, "at": at})).collect();
    if let Ok(bytes) = serde_json::to_vec(&json!({"entries": json_entries})) { let _ = write_private_atomic(path, &bytes); }
}
fn owner_log_mentions_ref(detail: &Value, r: &ExtractedRef) -> bool {
    let mut needles = Vec::new();
    if let Some(tok) = &r.api_ref { needles.push(format!("/api/files/{tok}")); }
    if !r.raw_url.is_empty() { needles.push(r.raw_url.clone()); }
    detail["log"].as_array().into_iter().flatten().any(|e| {
        let w = e["who"].as_str().unwrap_or("").trim().to_ascii_lowercase();
        let txt = e["text"].as_str().unwrap_or("");
        (w == "owner" || w.starts_with("owner ")) && needles.iter().any(|n| {
            let mut from = 0;
            while let Some(rel) = txt[from..].find(n.as_str()) {
                let end = from + rel + n.len();
                if !txt.as_bytes().get(end).is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) { return true; }
                from += rel + 1;
            }
            false
        })
    })
}
fn check_item_collisions(tid: i64, title_hint: &str, raw_outcome: &str, imgs: &[ExtractedRef], batch: &HashMap<String, i64>, ledger: &HashMap<String, i64>, hive: Hive) -> Result<Vec<String>, String> {
    if imgs.is_empty() { return Ok(Vec::new()); }
    let cols: Vec<bool> = imgs.iter().map(|im| im.keys.iter().any(|k| batch.get(k).is_some_and(|&o| o != tid) || ledger.get(k).is_some_and(|&o| o != tid))).collect();
    if !cols.iter().any(|&c| c) { return Ok(imgs.iter().flat_map(|i| i.keys.iter().cloned()).collect()); }
    let mut detail_cache: Option<Value> = None;
    let mut non_exempt = Vec::new();
    for (idx, img) in imgs.iter().enumerate() {
        if !cols[idx] { non_exempt.extend(img.keys.iter().cloned()); continue; }
        let iks: HashSet<&str> = img.keys.iter().map(String::as_str).collect();
        let has_fresh_other = imgs.iter().enumerate().any(|(j, o)| j != idx && !cols[j] && o.keys.iter().any(|ok| !iks.contains(ok.as_str())));
        if has_fresh_other && is_labeled_before(img) && has_before_after_comparison(title_hint, raw_outcome) { continue; }
        if detail_cache.is_none() { detail_cache = Some(hive("GET", &format!("/api/tasks/{tid}"), None).unwrap_or(Value::Null)); }
        let det = detail_cache.as_ref().unwrap();
        if (has_fresh_other && is_labeled_before(img) && has_before_after_comparison(det["task"]["title"].as_str().unwrap_or(""), raw_outcome)) || owner_log_mentions_ref(det, img) { continue; }
        return Err(recycled_error(&img.raw_url));
    }
    Ok(non_exempt)
}
pub(crate) struct PreparedOutcome { pub(crate) tid: i64, pub(crate) done: bool, pub(crate) outcome: String, pub(crate) record_keys: Vec<String> }
pub(crate) fn prepare_and_check_batch_with(items: &[&Value], folder: &str, project: &str, session: &str, brain_roots: &[PathBuf], ledger_path: &Path, hive: Hive) -> Result<Vec<PreparedOutcome>, String> {
    let scope = ledger_scope(project, folder);
    let ledger: HashMap<String, i64> = { let _g = ledger_lock().lock().unwrap(); load_ledger(ledger_path).into_iter().map(|(k, tid, _)| (k, tid)).collect() };
    let (mut batch, mut prepped) = (HashMap::<String, i64>::new(), Vec::with_capacity(items.len()));
    for &item in items {
        let tid = item["task"].as_i64().filter(|&n| n > 0).ok_or("give task as a positive number")?;
        let (done, raw_outcome) = (item["done"] == true, item["outcome"].as_str().unwrap_or(""));
        if done && raw_outcome.trim().is_empty() && item["outcome_html"].as_str().unwrap_or("").trim().is_empty() && item["outcome_diff"].as_str().unwrap_or("").trim().is_empty() {
            return Err(format!("Cannot mark task #{tid} done without a concrete `outcome`, `outcome_html`, or `outcome_diff` describing what has ALREADY been delivered, rendered, or verified."));
        }
        let mut keys = Vec::new();
        if done && !raw_outcome.trim().is_empty() {
            let imgs = extract_outcome_images(raw_outcome, &scope, folder, session, brain_roots);
            keys = check_item_collisions(tid, "", raw_outcome, &imgs, &batch, &ledger, hive)?;
            for k in &keys { batch.entry(k.clone()).or_insert(tid); }
        }
        prepped.push((tid, done, raw_outcome, keys));
    }
    let mut out = Vec::with_capacity(items.len());
    for (tid, done, raw_outcome, mut keys) in prepped {
        let uploaded = upload_local_outcome_images_in(raw_outcome, folder, session, brain_roots, hive);
        if done && uploaded != raw_outcome {
            let post_imgs = extract_outcome_images(&uploaded, &scope, folder, session, brain_roots);
            for k in check_item_collisions(tid, "", &uploaded, &post_imgs, &batch, &ledger, hive)? { batch.entry(k.clone()).or_insert(tid); if !keys.contains(&k) { keys.push(k); } }
        }
        out.push(PreparedOutcome { tid, done, outcome: uploaded, record_keys: keys });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[test]
    fn blocks_recycled_batch_and_cross_task_images_with_safe_exemptions() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let dir = std::env::temp_dir().join(format!("hive-om-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (ledger, shot_a, shot_b_dup, shot_c) = (dir.join("ledger.json"), dir.join("a.png"), dir.join("b_copy.png"), dir.join("c.png"));
        std::fs::write(&shot_a, b"\x89PNG\r\n\x1a\nSAME-BYTES").unwrap();
        std::fs::write(&shot_b_dup, b"\x89PNG\r\n\x1a\nSAME-BYTES").unwrap();
        std::fs::write(&shot_c, b"\x89PNG\r\n\x1a\nUNIQUE-NEW").unwrap();
        let next_id = RefCell::new(100i64);
        let hive = |m: &str, p: &str, _b: Option<&Value>| -> Result<Value, String> {
            if m == "POST" && p.starts_with("/api/files?") { let mut id = next_id.borrow_mut(); *id += 1; return Ok(json!({"path": format!("/var/lib/hive/files/{}-shot.png", *id)})); }
            if m == "GET" && p == "/api/tasks/50" { return Ok(json!({"task":{"id":50,"title":"Check owner image"},"log":[{"who":"owner","text":"See [image](/api/files/101)"}]})); }
            Ok(json!({"task":{"id":99,"title":"Task"},"log":[]}))
        };
        let i1 = json!({"task":10,"done":true,"outcome":format!("Done\n![A]({})", shot_a.display())});
        let i2 = json!({"task":11,"done":true,"outcome":format!("Done\n![B]({})", shot_b_dup.display())});
        assert!(prepare_and_check_batch_with(&[&i1, &i2], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).err().unwrap().contains("Recycled screenshot blocked:"));
        let u1 = json!({"task":10,"done":true,"outcome":"Done\n![A](/api/files/777)"});
        let u2 = json!({"task":11,"done":true,"outcome":"Done\n![B](/api/files/777)"});
        assert!(prepare_and_check_batch_with(&[&u1, &u2], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_err());
        let prep1 = prepare_and_check_batch_with(&[&i1], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).unwrap();
        assert!(prep1[0].outcome.contains("/api/files/101"));
        record_ledger_keys(&ledger, 10, &prep1[0].record_keys);
        assert!(prepare_and_check_batch_with(&[&i1], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_ok());
        let t12_dup = json!({"task":12,"done":true,"outcome":format!("Fixed\n![Proof]({})", shot_b_dup.display())});
        let t12_api = json!({"task":12,"done":true,"outcome":"Fixed\n![Proof](/api/files/101)"});
        assert!(prepare_and_check_batch_with(&[&t12_dup], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_err());
        assert!(prepare_and_check_batch_with(&[&t12_api], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_err());
        let ba_ok = json!({"task":13,"done":true,"outcome":format!("Before/after polish:\n![Before]({})\n![After]({})", shot_a.display(), shot_c.display())});
        let ba_bad = json!({"task":14,"done":true,"outcome":format!("Before/after polish:\n![Before]({})\n![After]({})", shot_a.display(), shot_b_dup.display())});
        assert!(prepare_and_check_batch_with(&[&ba_ok], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_ok());
        assert!(prepare_and_check_batch_with(&[&ba_bad], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_err());
        let t50_own = json!({"task":50,"done":true,"outcome":"Checked owner attachment.\n![Owner](/api/files/101)"});
        assert!(prepare_and_check_batch_with(&[&t50_own], &dir.to_string_lossy(), "demo", "s1", &[], &ledger, &hive).is_ok());
        let bulk: Vec<String> = (0..520).map(|n| format!("proj:demo::file:{n}")).collect();
        record_ledger_keys(&ledger, 99, &bulk);
        assert_eq!(load_ledger(&ledger).len(), MAX_LEDGER_ENTRIES);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
