//! Human-readable outbound approval formatting: compose URL decoding, typed/page/JS extraction,
//! clean human titles, and JS-free previews with raw technical details tucked away.
use serde_json::{json, Value};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutboundDraft {
    pub kind: &'static str, pub to: String, pub cc: String, pub bcc: String,
    pub subject: String, pub body: String, pub site_host: String, pub site_label: String, pub raw_detail: String,
}

fn hex(b: u8) -> Option<u8> { match b { b'0'..=b'9' => Some(b - b'0'), b'a'..=b'f' => Some(b - b'a' + 10), b'A'..=b'F' => Some(b - b'A' + 10), _ => None } }

pub fn percent_decode(input: &str, plus_as_space: bool) -> String { decode_impl(input, plus_as_space, false) }
pub fn decode_recipient_param(input: &str) -> String { decode_impl(input, true, true).trim().into() }

fn decode_impl(input: &str, plus_as_space: bool, keep_email_plus: bool) -> String {
    let (b, mut out, mut i) = (input.as_bytes(), Vec::with_capacity(input.len()), 0);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() { if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) { out.push((h << 4) | l); i += 3; continue; } }
        let keep_plus = keep_email_plus && b[i] == b'+' && i > 0
            && !(i >= 3 && b[i - 3] == b'%' && matches!(&b[i - 2..i], b"2C" | b"2c" | b"20" | b"3B" | b"3b" | b"3C" | b"3c"))
            && (b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'.' | b'_' | b'-'))
            && { let r = &input[i + 1..]; let seg = &r[..r.find([',', ';', ' ', '<', '>', '+']).unwrap_or(r.len())]; (seg.contains('@') || seg.contains("%40")) && !["%2C", "%2c", "%20", "%3C"].iter().any(|k| seg.contains(k)) };
        out.push(if plus_as_space && b[i] == b'+' && !keep_plus { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).replace("\r\n", "\n").replace('\r', "\n")
}

pub fn host_of_url(raw: &str) -> String {
    let t = raw.trim().strip_prefix("Page:").map(str::trim).unwrap_or(raw.trim());
    let Some(a) = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")) else { return String::new() };
    let h = a.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    h.strip_prefix("www.").unwrap_or(&h).into()
}

pub fn is_mail_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    matches!(h.as_str(), "mail.google.com" | "inbox.google.com" | "mail.yahoo.com" | "mail.proton.me" | "mail.protonmail.com" | "app.fastmail.com" | "fastmail.com")
        || h.starts_with("outlook.") || h.starts_with("mail.") || h.starts_with("webmail.")
}

pub fn friendly_site_name(host: &str) -> String {
    match host.trim().trim_start_matches("www.").to_ascii_lowercase().as_str() {
        "mail.google.com" | "inbox.google.com" => "Gmail", "mail.yahoo.com" => "Yahoo Mail",
        "outlook.live.com" | "outlook.office.com" | "outlook.office365.com" | "outlook.cloud.microsoft" => "Outlook",
        "mail.proton.me" | "mail.protonmail.com" => "Proton Mail", "app.fastmail.com" | "fastmail.com" => "Fastmail",
        "x.com" | "twitter.com" => "X", "linkedin.com" => "LinkedIn", "threads.net" | "threads.com" => "Threads",
        "reddit.com" => "Reddit", "discord.com" => "Discord", "slack.com" => "Slack", "bsky.app" => "Bluesky",
        "instagram.com" => "Instagram", "facebook.com" => "Facebook", "youtube.com" | "studio.youtube.com" => "YouTube",
        "substack.com" => "Substack", other => other,
    }.into()
}

fn qpairs(qs: &str) -> Vec<(String, &str)> {
    qs.split('&').filter_map(|p| p.split_once('=').and_then(|(k, v)| { let k = percent_decode(k, true).trim().to_ascii_lowercase(); (!k.is_empty()).then_some((k, v)) })).collect()
}

pub fn extract_compose_url(raw: &str) -> Option<OutboundDraft> {
    let url = raw.trim().strip_prefix("Page:").map(str::trim).unwrap_or(raw.trim()).split_whitespace().next().unwrap_or("");
    let low = url.to_ascii_lowercase();
    if low.starts_with("mailto:") {
        let (addr, qs) = url[7..].split_once('?').unwrap_or((&url[7..], ""));
        let mut d = OutboundDraft { kind: "email", to: percent_decode(addr, false).trim().into(), raw_detail: url.into(), ..Default::default() };
        for (k, v) in qpairs(qs) { match k.as_str() { "to" if d.to.is_empty() => d.to = percent_decode(v, false).trim().into(), "cc" => d.cc = percent_decode(v, false).trim().into(), "bcc" => d.bcc = percent_decode(v, false).trim().into(), "subject" | "su" => d.subject = percent_decode(v, false).trim().into(), "body" => d.body = percent_decode(v, false).trim().into(), _ => {} } }
        return (!d.to.is_empty() || !d.subject.is_empty() || !d.body.is_empty()).then_some(d);
    }
    if !(low.starts_with("https://") || low.starts_with("http://")) { return None; }
    let (host, (pre_h, hash)) = (host_of_url(url), url.split_once('#').unwrap_or((url, "")));
    let (base, main_qs) = pre_h.split_once('?').unwrap_or((pre_h, ""));
    let mut pairs = qpairs(main_qs);
    if let Some((_, hq)) = hash.split_once('?') { pairs.extend(qpairs(hq)); }
    if pairs.is_empty() { return None; }
    let pl = base.to_ascii_lowercase();
    let mail = is_mail_host(&host) || pl.contains("/compose") || pairs.iter().any(|(k, v)| (k == "view" && v.eq_ignore_ascii_case("cm")) || (k == "fs" && *v == "1") || (k == "path" && v.to_ascii_lowercase().contains("compose"))) || (pairs.iter().any(|(k, v)| k == "to" && (v.contains('@') || v.contains("%40"))) && pairs.iter().any(|(k, _)| matches!(k.as_str(), "su" | "subject" | "body")));
    if mail {
        let mut d = OutboundDraft { kind: "email", site_host: host.clone(), site_label: friendly_site_name(&host), raw_detail: url.into(), ..Default::default() };
        for (k, v) in &pairs { match k.as_str() { "to" | "recipients" if d.to.is_empty() => d.to = decode_recipient_param(v), "cc" if d.cc.is_empty() => d.cc = decode_recipient_param(v), "bcc" if d.bcc.is_empty() => d.bcc = decode_recipient_param(v), "su" | "subject" if d.subject.is_empty() => d.subject = percent_decode(v, true).trim().into(), "body" if d.body.is_empty() => d.body = percent_decode(v, true).trim().into(), _ => {} } }
        if !d.to.is_empty() || !d.cc.is_empty() || !d.bcc.is_empty() || !d.subject.is_empty() || !d.body.is_empty() { return Some(d); }
    }
    let get = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| percent_decode(v, true).trim().to_string()).unwrap_or_default();
    if matches!(host.as_str(), "x.com" | "twitter.com" | "threads.net" | "threads.com") && pl.contains("/intent/") { let body = get("text"); if !body.is_empty() { return Some(OutboundDraft { kind: "post", body, site_host: host.clone(), site_label: friendly_site_name(&host), raw_detail: url.into(), ..Default::default() }); } }
    if host == "reddit.com" && pl.contains("/submit") { let (subject, body) = (get("title"), get("text")); if !subject.is_empty() || !body.is_empty() { return Some(OutboundDraft { kind: "post", subject, body, site_host: host.clone(), site_label: friendly_site_name(&host), raw_detail: url.into(), ..Default::default() }); } }
    if matches!(host.as_str(), "wa.me" | "api.whatsapp.com") { let (to, body) = (get("phone"), get("text")); if !body.is_empty() { return Some(OutboundDraft { kind: "message", to, body, site_host: host, site_label: "WhatsApp".into(), raw_detail: url.into(), ..Default::default() }); } }
    None
}

pub fn is_likely_raw_js(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.starts_with('{') { return false; }
    let low = t.to_ascii_lowercase();
    ["(() =>", "(()=>{", "(()=>", "(function", "async (", "async(", "async function", "function ", "function(", "const ", "let ", "var ", "fetch(", "document.", "window.", "await "].iter().any(|p| low.starts_with(p))
        || ["document.queryselector", "document.getelementbyid", ".dispatchevent(", "xmlhttprequest", "new formdata(", "=> {", "=>{"].iter().any(|k| low.contains(k))
        || (low.contains(".click()") && ["document.", "queryselector", "const ", "let ", "var "].iter().any(|k| low.contains(k)))
        || ((low.contains("fetch(") || low.contains("fetch (")) && ["method:", "'post'", "\"post\"", "body:"].iter().any(|k| low.contains(k)))
}

fn fill_from_js(d: &mut OutboundDraft, code: &str) {
    let low = code.to_ascii_lowercase();
    let find = |keys: &[&str]| -> String {
        for key in keys { for pat in [format!("\"{key}\""), format!("'{key}'"), format!("{key}:"), format!("append('{key}'"), format!("append(\"{key}\"")] {
            let mut off = 0;
            while let Some(pos) = low[off..].find(&pat) {
                let s = off + pos + pat.len();
                let r = code[s..].trim_start().trim_start_matches([':', ',']).trim_start();
                if let Some(q) = r.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) {
                    let (mut out, mut esc) = (String::new(), false);
                    for ch in r[1..].chars() {
                        if esc { match ch { 'n' => out.push('\n'), 'r' => {}, 't' => out.push('\t'), o => out.push(o) }; esc = false; continue; }
                        if ch == '\\' { esc = true; continue; }
                        if ch == q { let v = out.trim().to_string(); if !v.is_empty() && !is_likely_raw_js(&v) && !matches!(v.to_ascii_lowercase().as_str(), "post" | "put" | "delete" | "get" | "application/json") { return v; } break; }
                        out.push(ch);
                    }
                }
                off = s;
            }
        } }
        String::new()
    };
    for (dst, ks) in [(&mut d.to, &["to", "recipients", "recipient"][..]), (&mut d.cc, &["cc"]), (&mut d.bcc, &["bcc"]), (&mut d.subject, &["subject", "title"]), (&mut d.body, &["body", "message", "text", "content"])] { if dst.is_empty() { *dst = find(ks); } }
}

fn base_draft(ctx: &str) -> OutboundDraft {
    let h = host_of_url(ctx);
    extract_compose_url(ctx).unwrap_or_else(|| OutboundDraft { site_host: h.clone(), site_label: if !h.is_empty() { friendly_site_name(&h) } else { hive_protocol::short(ctx.trim(), 48) }, ..Default::default() })
}

fn merge_missing(dst: &mut OutboundDraft, src: OutboundDraft) {
    if (dst.kind.is_empty() || dst.kind == "outbound") && !src.kind.is_empty() { dst.kind = src.kind; }
    for (d, s) in [(&mut dst.to, src.to), (&mut dst.cc, src.cc), (&mut dst.bcc, src.bcc), (&mut dst.subject, src.subject), (&mut dst.body, src.body), (&mut dst.site_host, src.site_host), (&mut dst.site_label, src.site_label), (&mut dst.raw_detail, src.raw_detail)] { if d.is_empty() { *d = s; } }
}

fn apply_labeled(d: &mut OutboundDraft, text: &str) {
    let (mut bl, mut in_b) = (Vec::new(), false);
    for line in text.lines() {
        let (t, low) = (line.trim(), line.trim().to_ascii_lowercase());
        if low.starts_with("page: http://") || low.starts_with("page: https://") { if let Some(u) = extract_compose_url(t) { merge_missing(d, u); } continue; }
        if !in_b { if let Some((rk, rv)) = t.split_once(':') { match (rk.trim().to_ascii_lowercase().as_str(), rv.trim()) {
            ("to" | "recipients" | "audience", v) => { if d.to.is_empty() { d.to = v.into(); } continue; }
            ("cc", v) => { if d.cc.is_empty() { d.cc = v.into(); } continue; } ("bcc", v) => { if d.bcc.is_empty() { d.bcc = v.into(); } continue; }
            ("subject", v) => { if d.subject.is_empty() { d.subject = v.into(); } continue; }
            ("body" | "message", v) => { in_b = true; if !v.is_empty() { bl.push(v); } continue; } _ => {}
        } } }
        bl.push(line);
    }
    let j = bl.join("\n").trim().to_string();
    if d.body.is_empty() && !j.is_empty() && !is_likely_raw_js(&j) { if let Some(u) = extract_compose_url(&j) { merge_missing(d, u); } else { d.body = j; } }
}

fn infer_kind(sig: &str, host: &str, to: &str, subj: &str) -> &'static str {
    let low = sig.to_ascii_lowercase();
    if is_mail_host(host) || to.contains('@') || ["email", "/mail/send", "sendemail", "resend.com", "sendgrid"].iter().any(|k| low.contains(k)) { return "email"; }
    if ["announce", "broadcast", "newsletter", "notify all", "notify everyone", "notify members"].iter().any(|k| low.contains(k)) { return "announcement"; }
    if low.contains("publish") || low.contains("go live") { return "publish"; }
    if ["purchase", "place order", "pay now", "buy now", "submitorder"].iter().any(|k| low.contains(k)) { return "purchase"; }
    if low.contains("delete") || low.contains("unpublish") || low.contains("remove permanently") { return "delete"; }
    if matches!(host, "x.com" | "twitter.com" | "threads.net" | "threads.com" | "bsky.app" | "linkedin.com" | "reddit.com" | "instagram.com" | "facebook.com") || low.contains("tweet") || low.contains("repost") || low.starts_with("post") { return "post"; }
    if matches!(host, "discord.com" | "slack.com" | "wa.me" | "api.whatsapp.com") || low.contains("message") || low.contains("sms") || low.contains("reply") { return "message"; }
    if !subj.is_empty() && !to.is_empty() { "email" } else { "outbound" }
}

pub fn build_outbound_title(d: &OutboundDraft, btn: &str) -> String {
    let site = if !d.site_label.is_empty() { d.site_label.as_str() } else { d.site_host.as_str() };
    let su = (!d.subject.trim().is_empty() && !d.subject.contains('\n') && d.subject.trim().chars().count() <= 56).then_some(d.subject.trim());
    let kind = if d.kind.is_empty() { infer_kind(btn, &d.site_host, &d.to, d.subject.trim()) } else { d.kind };
    let rec = { let ps: Vec<&str> = d.to.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).collect(); ps.first().map(|f| { let c = if f.chars().count() > 44 { f.split('<').nth(1).and_then(|s| s.split('>').next()).map(str::trim).unwrap_or(f) } else { f }; if ps.len() > 1 { format!("{c} + {} more", ps.len() - 1) } else { c.into() } }).unwrap_or_default() };
    let tail = |b: String| su.map_or(b.clone(), |s| format!("{b} — {s}"));
    let on = |v: &str| if site.is_empty() { v.into() } else { format!("{v} on {site}") };
    match kind {
        "email" => if !rec.is_empty() { tail(format!("Send email to {rec}")) } else if let Some(s) = su { format!("Send email — {s}") } else if matches!(site, "Gmail" | "Outlook" | "Yahoo Mail" | "Proton Mail" | "Fastmail") { format!("Send email via {site}") } else { on("Send email") },
        "announcement" => tail(on("Send announcement")),
        "publish" => { let b = btn.trim(); let v = if b.to_ascii_lowercase().starts_with("publish ") && b.len() <= 24 && !b.eq_ignore_ascii_case("publish now") { b } else { "Publish" }; tail(on(v)) }
        "post" => tail(if site.is_empty() { "Publish post".into() } else { format!("Post on {site}") }),
        "message" => if !rec.is_empty() { if site.is_empty() { format!("Send message to {rec}") } else { format!("Send message to {rec} on {site}") } } else { on("Send message") },
        "purchase" => on("Complete purchase"), "delete" => on("Delete or unpublish"),
        _ => if site.is_empty() { "Send outbound content".into() } else { format!("Send on {site}") },
    }
}

pub fn title_for_ui_action(verb: &str, clean_btn: &str, ctx: &str) -> String {
    let mut d = base_draft(ctx);
    d.kind = match verb { "Publish" => "publish", "Complete purchase" => "purchase", "Delete or unpublish" => "delete", _ => infer_kind(clean_btn, &d.site_host, &d.to, &d.subject) };
    build_outbound_title(&d, clean_btn)
}

pub fn title_for_js_action(code: &str, ctx: &str) -> String {
    let mut d = base_draft(ctx); fill_from_js(&mut d, code);
    d.kind = infer_kind(code, &d.site_host, &d.to, &d.subject); build_outbound_title(&d, "")
}

pub fn serialize_outbound_preview(d: &OutboundDraft) -> String {
    let site = if !d.site_label.is_empty() { d.site_label.as_str() } else { d.site_host.as_str() };
    let loc = if site.is_empty() { String::new() } else { format!(" on {site}") };
    let fb = match d.kind { "email" => if site.is_empty() { "Sends this email immediately.".into() } else { format!("Sends this email via {site}.") }, "announcement" => format!("Sends a live announcement{loc}."), "publish" => format!("Publishes live content{loc}."), "post" => format!("Publishes this post{loc}."), "message" => format!("Sends this message{loc}."), "purchase" => format!("Completes this purchase{loc}."), "delete" => format!("Permanently deletes or unpublishes content{loc}."), _ => format!("Submits this outbound action{loc}.") };
    let mut o = serde_json::Map::new(); o.insert("format".into(), json!("outbound_preview"));
    if !d.kind.is_empty() { o.insert("kind".into(), json!(d.kind)); }
    for (k, v) in [("to", &d.to), ("cc", &d.cc), ("bcc", &d.bcc), ("subject", &d.subject)] { if !v.trim().is_empty() { o.insert(k.into(), json!(v.trim())); } }
    let body = if !d.body.trim().is_empty() { d.body.trim().into() } else if d.to.is_empty() && d.subject.is_empty() { fb } else { String::new() };
    if !body.is_empty() { o.insert("body".into(), json!(hive_protocol::short(&body, 6000))); }
    if !d.raw_detail.trim().is_empty() { o.insert("raw_detail".into(), json!(hive_protocol::short(d.raw_detail.trim(), 2000))); }
    Value::Object(o).to_string()
}

pub fn format_browser_approval(code: Option<&str>, label: &str, role: &str, ctx: &str, excerpt: &str, typed: &[(String, String)], explicit: &str) -> Option<(String, String)> {
    match code { Some(c) => super::classify_browser_js_publish(c, ctx)?, None => super::classify_ui_publish_action(label, role, ctx)? };
    let mut d = base_draft(ctx);
    if !explicit.trim().is_empty() { apply_labeled(&mut d, explicit); }
    for (lbl, val) in typed {
        let (l, v) = (lbl.trim().to_ascii_lowercase(), val.trim());
        if v.is_empty() { continue; }
        if matches!(l.as_str(), "to" | "recipients" | "recipient" | "send to") || l.starts_with("to ") { d.to = v.into(); }
        else if l == "cc" || l.starts_with("cc ") { d.cc = v.into(); } else if l == "bcc" || l.starts_with("bcc ") { d.bcc = v.into(); }
        else if l.contains("subject") || l == "title" || l == "headline" { d.subject = v.into(); }
        else if ["body", "message", "compose", "post", "reply", "comment", "what's happening"].iter().any(|k| l.contains(k)) || v.len() >= 24 { d.body = v.into(); }
    }
    if let Some(c) = code { fill_from_js(&mut d, c); d.raw_detail = hive_protocol::short(c.trim(), 2000); }
    if !excerpt.trim().is_empty() { apply_labeled(&mut d, excerpt); }
    d.kind = infer_kind(code.unwrap_or(label), &d.site_host, &d.to, &d.subject);
    Some((build_outbound_title(&d, if code.is_some() { "" } else { label }), serialize_outbound_preview(&d)))
}

pub fn format_outbound_tool_summary(name: &str, args: &Value) -> String {
    let g = |k: &str| args[k].as_str().unwrap_or("").trim().to_string();
    let to = { let v = g("to"); if v.is_empty() { g("recipient") } else { v } };
    build_outbound_title(&OutboundDraft { kind: if name.contains("email") { "email" } else { "message" }, to, subject: g("subject"), ..Default::default() }, "")
}

fn first_field_str(objs: &[&Value], keys: &[&str]) -> String {
    for obj in objs.iter().filter(|o| o.is_object()) {
        for k in keys {
            match &obj[*k] {
                Value::String(s) if !s.trim().is_empty() => return s.trim().into(),
                Value::Number(n) => return n.to_string(),
                Value::Array(arr) => {
                    let ps: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from).or_else(|| ["email", "address", "name", "id"].iter().find_map(|sub| v[*sub].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)))).collect();
                    if !ps.is_empty() { return ps.join(", "); }
                }
                _ => {}
            }
        }
    }
    String::new()
}

fn split_mcp_tool(raw_tool: &str, args: &Value) -> (String, String, Value) {
    let low = raw_tool.trim().to_ascii_lowercase();
    let b = low.rsplit("__").next().unwrap_or(&low);
    let b = b.rsplit(':').next().unwrap_or(b);
    if b == "call_mcp_tool" || b.ends_with("mcp_tool") {
        let inner = ["ToolName", "tool_name", "name"].iter().find_map(|k| args[*k].as_str().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("");
        let srv = ["ServerName", "server_name", "server"].iter().find_map(|k| args[*k].as_str().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("");
        let ia = if args["Arguments"].is_object() { args["Arguments"].clone() } else if args["arguments"].is_object() { args["arguments"].clone() } else { args.clone() };
        return (srv.into(), inner.to_ascii_lowercase(), ia);
    }
    if let Some((s, t)) = raw_tool.trim().strip_prefix("mcp__").and_then(|r| r.split_once("__")).or_else(|| raw_tool.trim().split_once(':')) {
        return (s.trim().into(), t.trim().to_ascii_lowercase(), args.clone());
    }
    (String::new(), low, args.clone())
}

/// Classifies direct or `call_mcp_tool`-wrapped external MCP outbound send/post tools and
/// returns `(human_summary, outbound_preview_json)` for Hive's floating Approval HUD.
pub fn classify_external_mcp_outbound(tool_name: &str, args: &Value) -> Option<(String, String)> {
    let (server, inner_tool, ia) = split_mcp_tool(tool_name, args);
    let b = inner_tool.rsplit("__").next().unwrap_or(&inner_tool);
    let base = b.rsplit(':').next().unwrap_or(b).rsplit('/').next().unwrap_or(b);
    let ok = matches!(base, "send_email" | "reply_or_forward_email" | "schedule_email" | "create_announcement" | "mirror_announcement_to_discord" | "manage_social_post" | "hub_post")
        || ["_send_message", "_post_message", "_publish_post"].iter().any(|suf| base.len() > suf.len() && base.ends_with(suf));
    if !ok || (base == "manage_social_post" && matches!(ia["action"].as_str().unwrap_or("").trim().to_ascii_lowercase().as_str(), "list" | "get" | "read" | "fetch" | "status" | "search")) { return None; }
    let objs = [&ia, if ia["body"].is_object() { &ia["body"] } else { &Value::Null }];
    let platform = first_field_str(&objs, &["platform", "platforms"]);
    let raw_svc = if !platform.is_empty() { platform.as_str() } else if base.contains("discord") { "discord" } else { base.strip_suffix("_send_message").or_else(|| base.strip_suffix("_post_message")).or_else(|| base.strip_suffix("_publish_post")).unwrap_or(server.as_str()) };
    let site_label = match raw_svc.trim().to_ascii_lowercase().as_str() { "" | "hive" | "hive_hive" => String::new(), "discord" => "Discord".into(), "slack" => "Slack".into(), "gmail" => "Gmail".into(), "x" | "twitter" => "X".into(), "linkedin" => "LinkedIn".into(), "threads" => "Threads".into(), "reddit" => "Reddit".into(), "bluesky" | "bsky" => "Bluesky".into(), _ => raw_svc.trim().into() };
    let kind = if base.contains("email") { "email" } else if base.contains("announcement") { "announcement" } else if base.ends_with("_send_message") || base.ends_with("_post_message") { "message" } else if base.contains("post") { "post" } else { "outbound" };
    let d = OutboundDraft {
        kind, site_label, site_host: String::new(),
        to: first_field_str(&objs, &["to", "recipients", "recipient", "to_email", "to_emails", "email", "emails", "channel", "channel_id", "channel_name", "discord_channel", "room", "chat_id", "target", "audience", "thread_id", "path"]),
        cc: first_field_str(&objs, &["cc", "cc_emails"]), bcc: first_field_str(&objs, &["bcc", "bcc_emails"]),
        subject: first_field_str(&objs, &["subject", "title", "headline", "topic"]),
        body: first_field_str(&objs, &["body", "body_text", "text", "message", "content", "markdown", "caption", "post", "announcement", "body_html", "html"]),
        raw_detail: json!({"tool": base, "server": server, "args": ia}).to_string(),
    };
    Some((build_outbound_title(&d, ""), serialize_outbound_preview(&d)))
}

pub fn normalize_outbound_approval(tool: &str, action: &str, summary: &str, detail: &str, target_url: &str) -> (String, String) {
    if !(matches!(action, "publish_action" | "outbound_message") || matches!(tool, "publish_approval" | "browser_click" | "browser_js")) { return (summary.into(), detail.into()); }
    let (det, low_s) = (detail.trim(), summary.trim().to_ascii_lowercase());
    let robotic = low_s.is_empty() || low_s.starts_with("send or post on ") || low_s.starts_with("publish or send ") || low_s.starts_with("run javascript") || low_s.contains(": click \"") || low_s.contains(" via page script") || low_s.starts_with("http://") || low_s.starts_with("https://");
    let url_soup = det.starts_with("Page: http") || extract_compose_url(det).is_some() || (det.is_empty() && extract_compose_url(target_url).is_some());
    let raw_js = is_likely_raw_js(det);
    if !robotic && !url_soup && !raw_js { return (summary.into(), detail.into()); }
    let mut d = extract_compose_url(det).or_else(|| extract_compose_url(target_url)).unwrap_or_else(|| base_draft(if !target_url.trim().is_empty() { target_url } else { det }));
    if raw_js { fill_from_js(&mut d, det); d.raw_detail = hive_protocol::short(det, 2000); }
    else if det.starts_with('{') { if let Ok(v) = serde_json::from_str::<Value>(det) { if v["format"] == "outbound_preview" {
        let g = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
        if d.to.is_empty() { d.to = { let t = g("to"); if t.is_empty() { g("recipients") } else { t } }; }
        for (dst, k) in [(&mut d.cc, "cc"), (&mut d.bcc, "bcc"), (&mut d.subject, "subject"), (&mut d.raw_detail, "raw_detail")] { if dst.is_empty() { *dst = g(k); } }
        if d.body.is_empty() { d.body = { let b = g("body"); if b.is_empty() { g("text") } else { b } }; }
    } } } else { apply_labeled(&mut d, det); }
    d.kind = infer_kind(&format!("{summary} {}", if raw_js { det } else { "" }), &d.site_host, &d.to, &d.subject);
    (if robotic { build_outbound_title(&d, "") } else { summary.into() }, if url_soup || raw_js { serialize_outbound_preview(&d) } else { detail.into() })
}
