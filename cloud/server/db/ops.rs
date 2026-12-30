//! Pure SQLite project resolution/upsert, privacy/PII scrubbing, and feedback helpers.
use crate::{
    args,
    db::{now, objects, Db},
};
pub use crate::domain::{
    action_text, clean_ident, folder_basename, is_named_project, sanitize_quoted_numeric_keys,
    session_args, summary_text, Actor, Role, MAX_HANDOFF_HOPS, MAX_HELP_PER_TASK, SESSION_NAME_SQL,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub fn resolve_project_db(db: &Db, folder: &str, project: &str) -> String {
    let p = project.trim();
    let projs = db.all("select slug, title, path from projects where coalesce(status,'active')!='archived'", &[]);
    if is_named_project(p) && !hive_protocol::is_ephemeral_workspace_dir(p) {
        return crate::domain::canonical_project_slug_from_list(p, &projs);
    }
    let resolve_path = |raw: &str| -> String {
        let raw = raw.trim();
        if raw.is_empty() || hive_protocol::is_ephemeral_workspace_dir(raw) { return String::new(); }
        if let Some(r) = projs.iter().find(|r| !s(&r["path"]).trim().is_empty() && is_named_project(&s(&r["slug"])) && crate::db::folder_matches(raw, &s(&r["path"]))) {
            return s(&r["slug"]);
        }
        let via = crate::domain::canonical_project_slug_from_list(raw, &projs);
        if is_named_project(&via) { return via; }
        let inf = crate::db::infer_project_from_folder(&if raw.contains('\\') { raw.replace('\\', "/") } else { raw.to_string() });
        if is_named_project(&inf) { crate::domain::canonical_project_slug_from_list(&inf, &projs) } else { String::new() }
    };
    if p.contains('/') || p.contains('\\') {
        let r = resolve_path(p);
        if !r.is_empty() { return r; }
    }
    resolve_path(folder)
}

pub fn upsert_project_full_db(
    db: &Db, actor: Actor, slug: &str, title: &str, summary: &str,
    default_nodes: Option<&Value>, loc: (Option<&str>, Option<&str>),
) -> Result<Value, String> {
    let (path, node) = loc;
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can manage projects.".into()); }
    let raw_slug = slug.trim();
    if raw_slug.is_empty() { return Err("Give a project slug.".into()); }
    let ex = db.get("select * from projects where lower(slug)=lower(?) order by case when slug=? then 0 else 1 end, updated desc limit 1", args!(raw_slug, raw_slug));
    let slug = ex.as_ref().map(|r| s(&r["slug"])).filter(|x| !x.is_empty()).unwrap_or_else(|| raw_slug.to_string());
    let get = |k: &str| ex.as_ref().map(|r| s(&r[k])).unwrap_or_default();
    let (path, node) = (
        path.map(|p| p.trim().to_string()).unwrap_or_else(|| get("path")),
        node.map(|n| n.trim().to_string()).unwrap_or_else(|| get("node")),
    );
    let folder_base = folder_basename(&path);
    let title = if !folder_base.is_empty() {
        folder_base
    } else if !title.trim().is_empty() {
        title.trim().to_string()
    } else {
        let t = get("title");
        if t.is_empty() { slug.clone() } else { t }
    };
    let summary = if !summary.trim().is_empty() { short(summary.trim(), 500) } else { get("summary") };
    let nodes = default_nodes.filter(|v| v.is_array()).cloned()
        .unwrap_or_else(|| serde_json::from_str(&get("default_nodes")).unwrap_or(json!([])));
    db.run(
        "insert into projects(slug,title,summary,default_nodes,path,node,status,updated) values(?,?,?,?,?,?,'active',?) on conflict(slug) do update set title=excluded.title,summary=excluded.summary,default_nodes=excluded.default_nodes,path=excluded.path,node=excluded.node,status='active',updated=excluded.updated",
        args!(slug.clone(), title, summary, nodes.to_string(), path, node, now()),
    );
    db.bump();
    Ok(db.get("select * from projects where slug=?", args!(slug.clone())).unwrap_or(json!({"slug": slug})))
}

pub fn validate_task_view(html: &str) -> Result<(), String> {
    crate::db::view_guard::validate_task_view(html)
}

fn replace_spans(src: &str, spans: Vec<(usize, usize)>, rep: &str) -> (String, usize) {
    if spans.is_empty() { return (src.into(), 0); }
    let (mut out, mut cur, mut n) = (String::with_capacity(src.len()), 0, 0);
    for (s, e) in spans { if s >= cur && e <= src.len() { out.push_str(&src[cur..s]); out.push_str(rep); cur = e; n += 1; } }
    out.push_str(&src[cur..]);
    (out, n)
}

fn bearer_hex_secret_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if ok && s.get(i..i + 7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")) {
            let mut ts = i + 7;
            while ts < b.len() && matches!(b[ts], b' ' | b'\t') { ts += 1; }
            let mut te = ts;
            while te < b.len() && (b[te].is_ascii_alphanumeric() || b"._~+/=-".contains(&b[te])) { te += 1; }
            if te - ts >= 12 { out.push((ts, te)); i = te; continue; }
        }
        if ok && b[i].is_ascii_hexdigit() {
            let mut e = i;
            let (mut dig, mut alp) = (false, false);
            while e < b.len() && b[e].is_ascii_hexdigit() { dig |= b[e].is_ascii_digit(); alp |= b[e].is_ascii_alphabetic(); e += 1; }
            if e - i >= 32 && dig && alp && (e == b.len() || !b[e].is_ascii_alphanumeric()) { out.push((i, e)); i = e; continue; }
        }
        if ok && b[i..].starts_with(b"eyJ") {
            let mut e = i;
            let mut dots = 0;
            while e < b.len() && (b[e].is_ascii_alphanumeric() || b"._-".contains(&b[e])) { if b[e] == b'.' { dots += 1; } e += 1; }
            if dots == 2 && e - i >= 24 { out.push((i, e)); i = e; continue; }
        }
        i += 1;
    }
    out
}

fn phone_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    let dig = |p: usize, n: usize| p + n <= b.len() && b[p..p + n].iter().all(u8::is_ascii_digit);
    let sep = |c: u8| matches!(c, b'-' | b'.' | b' ');
    while i < b.len() {
        let ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'.' | b'_'));
        if ok && (b[i].is_ascii_digit() || matches!(b[i], b'+' | b'(')) {
            let (mut p, has_plus) = (i, b[i] == b'+');
            if has_plus {
                p += 1;
                let cc = p;
                while p < b.len() && p - cc < 3 && b[p].is_ascii_digit() { p += 1; }
                if p > cc && p < b.len() && sep(b[p]) { p += 1; }
            } else if b[p] == b'1' && p + 1 < b.len() && sep(b[p + 1]) { p += 2; }
            let mut end = 0;
            if p + 12 <= b.len() && b[p] == b'(' && dig(p + 1, 3) && b[p + 4] == b')' {
                let q = if p + 5 < b.len() && sep(b[p + 5]) { p + 6 } else { p + 5 };
                if dig(q, 3) && q + 7 < b.len() && sep(b[q + 3]) && dig(q + 4, 4) { end = q + 8; }
            } else if dig(p, 3) && p + 11 < b.len() && sep(b[p + 3]) && dig(p + 4, 3) && sep(b[p + 7]) && dig(p + 8, 4) {
                end = p + 12;
            } else if has_plus {
                let (mut q, mut dc, mut sc) = (i + 1, 0usize, 0usize);
                while q < b.len() && (b[q].is_ascii_digit() || matches!(b[q], b'-' | b' ' | b'.' | b'(' | b')')) {
                    if b[q].is_ascii_digit() { dc += 1; } else { sc += 1; }
                    q += 1;
                }
                while q > i + 1 && !b[q - 1].is_ascii_digit() { q -= 1; }
                if (10..=15).contains(&dc) && (sc >= 1 || dc >= 11) { end = q; }
            }
            if end > i && (end == b.len() || !(b[end].is_ascii_alphanumeric() || matches!(b[end], b'.' | b'_'))) {
                out.push((i, end)); i = end; continue;
            }
        }
        i += 1;
    }
    out
}

fn street_address_spans(s: &str) -> Vec<(usize, usize)> {
    const FULL: &[&str] = &["street", "avenue", "boulevard", "parkway", "terrace", "highway", "blvd", "pkwy", "ave"];
    const CAP_ONLY: &[&str] = &["st", "rd", "road", "dr", "drive", "ln", "lane", "ct", "court", "pl", "place", "way", "cir", "circle", "trl", "trail", "hwy", "sq", "square"];
    const DIR: &[&str] = &["N", "S", "E", "W", "NE", "NW", "SE", "SW"];
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'#' | b'.' | b'-' | b'_' | b'/' | b':'));
        if ok && b[i].is_ascii_digit() && b[i] != b'0' {
            let mut p = i;
            while p < b.len() && b[p].is_ascii_digit() { p += 1; }
            if p - i <= 6 && p < b.len() && b[p].is_ascii_alphabetic() && p + 1 < b.len() && b[p + 1] == b' ' { p += 1; }
            if (1..=7).contains(&(p - i)) && p < b.len() && b[p] == b' ' {
                let (mut cur, mut words, mut matched_end) = (p, Vec::<(&str, usize)>::new(), 0usize);
                while words.len() < 5 && cur < b.len() && b[cur] == b' ' {
                    while cur < b.len() && b[cur] == b' ' { cur += 1; }
                    let ws = cur;
                    while cur < b.len() && (b[cur].is_ascii_alphanumeric() || matches!(b[cur], b'.' | b'\'' | b'-')) { cur += 1; }
                    if cur == ws { break; }
                    let raw_tok = &s[ws..cur];
                    let tok = raw_tok.trim_end_matches('.');
                    let low = tok.to_ascii_lowercase();
                    if !words.is_empty() && (FULL.contains(&low.as_str()) || CAP_ONLY.contains(&low.as_str())) {
                        let is_cap_word = |w: &str| {
                            let w = w.trim_end_matches('.');
                            w.bytes().next().is_some_and(|c| c.is_ascii_uppercase())
                                || (w.bytes().next().is_some_and(|c| c.is_ascii_digit()) && (w.ends_with("st") || w.ends_with("nd") || w.ends_with("rd") || w.ends_with("th")))
                        };
                        let stop = |w: &str| matches!(w.to_ascii_lowercase().as_str(), "in" | "on" | "to" | "of" | "for" | "with" | "and" | "or" | "is" | "at" | "by" | "the" | "a" | "an");
                        let valid = if FULL.contains(&low.as_str()) { !words.iter().any(|(w, _)| stop(w)) } else { words.iter().all(|(w, _)| is_cap_word(w)) && tok.bytes().next().is_some_and(|c| c.is_ascii_uppercase()) };
                        if valid { matched_end = cur; break; }
                    }
                    words.push((raw_tok, cur));
                }
                if matched_end > i {
                    let mut e = matched_end;
                    if e < b.len() && b[e] == b' ' {
                        let ds = e + 1;
                        let mut de = ds;
                        while de < b.len() && b[de].is_ascii_alphabetic() { de += 1; }
                        if DIR.contains(&&s[ds..de]) && (de == b.len() || !b[de].is_ascii_alphanumeric()) { e = de; }
                    }
                    for _ in 0..2 {
                        let rest = &s[e..];
                        let t = rest.trim_start_matches([',', ' ']);
                        let off = e + (rest.len() - t.len());
                        if let Some(u) = ["apt", "suite", "ste", "unit", "#"].iter().find(|p| t.len() > p.len() && t[..p.len()].eq_ignore_ascii_case(p)) {
                            let mut q = off + u.len();
                            while q < b.len() && matches!(b[q], b'.' | b' ' | b'#') { q += 1; }
                            let vs = q;
                            while q < b.len() && (b[q].is_ascii_alphanumeric() || b[q] == b'-') { q += 1; }
                            if q > vs { e = q; continue; }
                        }
                        if rest.starts_with(", ") {
                            let after = &s[e + 2..];
                            if let Some(c2) = after.find(", ").filter(|&k| k > 1 && k <= 28 && after[..k].bytes().all(|x| x.is_ascii_alphabetic() || matches!(x, b' ' | b'.' | b'-'))) {
                                let st_pos = e + 2 + c2 + 2;
                                if st_pos + 8 <= b.len() && b[st_pos].is_ascii_uppercase() && b[st_pos + 1].is_ascii_uppercase() && b[st_pos + 2] == b' ' && b[st_pos + 3..st_pos + 8].iter().all(u8::is_ascii_digit) {
                                    let mut ze = st_pos + 8;
                                    if ze + 5 <= b.len() && b[ze] == b'-' && b[ze + 1..ze + 5].iter().all(u8::is_ascii_digit) { ze += 5; }
                                    e = ze;
                                }
                            }
                        }
                        break;
                    }
                    out.push((i, e)); i = e; continue;
                }
            }
        }
        i += 1;
    }
    out
}

pub fn scrub_pii_counted(raw: &str) -> (String, usize) {
    let (s, mut n) = replace_spans(raw, crate::memory::url_cred_spans(raw), "[redacted-credentials]");
    let (s, c) = replace_spans(&s, crate::memory::secret_token_spans(&s), "[redacted-token]"); n += c;
    let (s, c) = replace_spans(&s, bearer_hex_secret_spans(&s), "[redacted-token]"); n += c;
    let (s, c) = replace_spans(&s, crate::memory::luhn_pan_spans(&s), "[redacted-card]"); n += c;
    let (b, mut out, mut i) = (s.as_bytes(), String::with_capacity(s.len()), 0);
    while i < b.len() {
        let ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let plen = if ok && s[i..].starts_with("/Users/") { 7 }
            else if ok && s[i..].starts_with("/home/") { 6 }
            else if ok && i + 9 < b.len() && b[i].is_ascii_alphabetic() && b[i + 1] == b':' && s.get(i + 2..i + 9).is_some_and(|p| p.eq_ignore_ascii_case("\\users\\") || p.eq_ignore_ascii_case("/users/")) { 9 }
            else { 0 };
        if plen > 0 {
            let mut end = i + plen;
            while end < b.len() && !b[end].is_ascii_whitespace() && !b"/\\\"',;)]}>?#".contains(&b[end]) { end += 1; }
            if end > i + plen { out.push('~'); n += 1; i = end; continue; }
        }
        let ch = s[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    let (b, mut espans, mut i) = (out.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'@' {
            let (mut ls, mut re) = (i, i + 1);
            while ls > 0 && (b[ls - 1].is_ascii_alphanumeric() || b"._%+-".contains(&b[ls - 1])) { ls -= 1; }
            while re < b.len() && (b[re].is_ascii_alphanumeric() || b".-".contains(&b[re])) { re += 1; }
            while re > i + 1 && matches!(b[re - 1], b'.' | b'-') { re -= 1; }
            let dom = &out[i + 1..re];
            if ls < i && dom.contains('.') && dom.rsplit('.').next().is_some_and(|t| t.len() >= 2 && t.bytes().all(|x| x.is_ascii_alphabetic())) && !out[..ls].ends_with("://") {
                espans.push((ls, re)); i = re; continue;
            }
        }
        i += 1;
    }
    let (out, c) = replace_spans(&out, espans, "[redacted-email]"); n += c;
    let (out, c) = replace_spans(&out, phone_spans(&out), "[redacted-phone]"); n += c;
    let (out, c) = replace_spans(&out, street_address_spans(&out), "[redacted-address]"); n += c;
    (out, n)
}

pub fn scrub_privacy(raw: &str) -> String { scrub_pii_counted(raw).0 }

pub fn sanitize_demo_value(key: &str, v: &Value, redacted: &mut usize) -> Value {
    let k = key.trim().to_ascii_lowercase();
    match v {
        Value::Object(m) => Value::Object(m.iter().map(|(ck, cv)| (ck.clone(), sanitize_demo_value(ck, cv, redacted))).collect()),
        Value::Array(a) => Value::Array(a.iter().take(3).map(|x| sanitize_demo_value(key, x, redacted)).collect()),
        Value::String(txt) => {
            if txt.trim().is_empty() { return json!(""); }
            if crate::memory::looks_like_secret(&k, txt) { *redacted += 1; return json!("[demo-placeholder]"); }
            let (clean, hits) = scrub_pii_counted(txt);
            if hits > 0 { *redacted += hits; }
            let low = txt.to_ascii_lowercase();
            let demo = if k.contains("email") { Some("demo@example.com") }
                else if k.contains("phone") || k.contains("tel") { Some("555-0100") }
                else if k.contains("address") || k.contains("street") { Some("123 Demo St") }
                else if k.contains("path") || k.contains("home") || k.contains("dir") { Some("~/demo") }
                else if k.contains("worker") || k.contains("endpoint") || k.contains("webhook") || k.contains("base_url") || k.contains("api_url") || low.contains(".workers.dev") || low.contains(".pages.dev") { Some("https://demo.example.com") }
                else if matches!(k.as_str(), "owner" | "user" | "username" | "author" | "contact" | "person" | "recipient" | "from" | "to") { Some("Demo User") }
                else if k.contains("location") || k.contains("city") { Some("Demo City") }
                else { None };
            if let Some(d) = demo { if hits == 0 && txt != d { *redacted += 1; } json!(d) } else { json!(clean) }
        }
        _ => v.clone(),
    }
}

pub(crate) fn upstream_feedback_repo() -> Option<String> {
    std::env::var("HIVE_UPSTREAM_FEEDBACK").ok()
        .filter(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
        .and_then(|_| std::env::var("HIVE_FEEDBACK_REPO").ok())
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
}

pub fn report_feedback_db(db: &Db, version: &str, category: &str, summary: &str, detail: &str, component: &str) -> Result<Value, String> {
    let summary = scrub_privacy(summary.trim());
    if summary.is_empty() { return Err("Give a short summary of the bug or gap.".into()); }
    let cat = match category.trim().to_ascii_lowercase().as_str() { "ux" | "gap" | "perf" | "harness" => category.trim(), _ => "bug" };
    let (detail, comp) = (scrub_privacy(detail.trim()), scrub_privacy(component.trim()));
    let mut obj = objects::put_object_db(db, &json!({"kind": "feedback", "scope": if comp.is_empty() { String::new() } else { format!("component:{comp}") }, "status": "open", "title": short(&summary, 180), "data": {"category": cat, "component": comp, "detail": short(&detail, 2000), "version": version}}))?;
    if let Some(repo) = upstream_feedback_repo() {
        let body = format!("Category: `{cat}`\nComponent: `{comp}`\nHive version: `{version}`\n\n{}", short(&detail, 1800));
        if let Ok(out) = std::process::Command::new("gh").args(["issue", "create", "--repo", &repo, "--title", &format!("[{cat}] {}", short(&summary, 120)), "--body", &body]).output() {
            if out.status.success() { obj["upstream_url"] = json!(String::from_utf8_lossy(&out.stdout).trim().to_string()); }
        }
    }
    Ok(obj)
}
