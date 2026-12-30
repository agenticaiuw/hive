//! Embedded HTML browser proxy with SSRF guards and element-picker injection (`/api/browser/proxy`).

use super::s;
use crate::{args, hive::Hive, http::{Req, Res}};
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

const MAX_PROXY_BYTES: u64 = 5 * 1024 * 1024;

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4.is_unspecified(),
        IpAddr::V6(v6) => {
            let s0 = v6.segments()[0];
            v6.is_unspecified() || (s0 & 0xffc0) == 0xfe80 || (s0 & 0xfe00) == 0xfc00
                || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_link_local() || v4.is_unspecified())
        }
    }
}

pub(super) fn validate_browser_url(raw: &str) -> Result<String, (u16, &'static str)> {
    let url = raw.trim();
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err((400, "Invalid URL."));
    }
    let (rest, def_port) = if let Some(r) = url.strip_prefix("https://") { (r, 443u16) }
        else if let Some(r) = url.strip_prefix("http://") { (r, 80u16) }
        else { return Err((400, "URL must start with http:// or https://.")); };
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let Some((h, tail)) = v6.split_once(']') else { return Err((400, "Malformed IPv6 host.")); };
        (h, tail.strip_prefix(':').and_then(|s| s.parse::<u16>().ok()).unwrap_or(def_port))
    } else if let Some((h, ps)) = hostport.rsplit_once(':') {
        (h, ps.parse::<u16>().unwrap_or(def_port))
    } else {
        (hostport, def_port)
    };
    let low = host.trim().to_ascii_lowercase();
    if low.is_empty() { return Err((400, "Missing host in URL.")); }
    if matches!(low.as_str(), "metadata.google.internal" | "metadata.goog" | "instance-data") {
        return Err((403, "Blocked cloud metadata address."));
    }
    if let Ok(ip) = low.parse::<IpAddr>() {
        if is_blocked_ip(ip) { return Err((403, "Blocked cloud metadata or link-local IP.")); }
    } else if let Ok(addrs) = (low.as_str(), port).to_socket_addrs() {
        for addr in addrs {
            if is_blocked_ip(addr.ip()) { return Err((403, "Blocked cloud metadata or link-local IP.")); }
        }
    }
    Ok(url.to_string())
}

pub(super) fn inject_proxy_html(html: &str, final_url: &str) -> String {
    let base_href = final_url.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let url_js = serde_json::to_string(final_url).unwrap_or_else(|_| "\"\"".into()).replace('<', "\\u003c");
    let err_hook = format!(
        r#"<script data-hive-console="1">(()=>{{const U={url_js};const send=m=>{{try{{const s=String(m||'').trim().slice(0,240);if(s)window.parent.postMessage({{type:'hive-console-error',url:U,message:s}},'*');}}catch{{}}}};const oe=console.error;console.error=function(...a){{send(a.map(x=>x&&x.message?x.message:typeof x==='object'?(()=>{{try{{return JSON.stringify(x);}}catch{{return String(x);}}}})():String(x)).join(' '));return oe&&oe.apply(console,a);}};window.addEventListener('error',e=>send(e&&(e.message||(e.error&&e.error.message))||'Script error'));window.addEventListener('unhandledrejection',e=>send(e&&e.reason&&(e.reason.message||String(e.reason))||'Unhandled rejection'));}})();</script>"#
    );
    let picker = format!(
        r#"<script data-hive-picker="1">(()=>{{const PAGE_URL={url_js};let on=false,ov=null,lbl=null,cur=null;const css=el=>{{if(!el||el.nodeType!==1)return'';if(el.id)return'#'+CSS.escape(el.id);const p=[];let c=el;while(c&&c.nodeType===1&&p.length<5){{let s=c.tagName.toLowerCase();const cls=[...c.classList].filter(Boolean).slice(0,2);if(cls.length)s+='.'+cls.map(x=>CSS.escape(x)).join('.');const sib=c.parentElement?[...c.parentElement.children].filter(x=>x.tagName===c.tagName):[];if(sib.length>1)s+=':nth-of-type('+(sib.indexOf(c)+1)+')';p.unshift(s);c=c.parentElement;}}return p.join(' > ');}};const ensure=()=>{{if(ov)return;ov=document.createElement('div');ov.style.cssText='position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #2563eb;background:rgba(37,99,235,0.14);border-radius:3px;display:none;box-sizing:border-box';lbl=document.createElement('div');lbl.style.cssText='position:fixed;pointer-events:none;z-index:2147483647;background:#2563eb;color:#fff;font:600 11px/1.2 ui-monospace,SFMono-Regular,Menlo,monospace;padding:2px 6px;border-radius:3px;display:none;max-width:360px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap';document.documentElement.append(ov,lbl);}};const hide=()=>{{if(ov)ov.style.display='none';if(lbl)lbl.style.display='none';cur=null;}};const show=el=>{{if(!on||!el||el===ov||el===lbl||el===document.documentElement)return;ensure();cur=el;const r=el.getBoundingClientRect();ov.style.cssText+=';display:block;left:'+r.left+'px;top:'+r.top+'px;width:'+r.width+'px;height:'+r.height+'px';const tag=el.tagName.toLowerCase(),id=el.id?'#'+el.id:'',cls=[...el.classList].slice(0,2).map(c=>'.'+c).join('');lbl.textContent='<'+tag+id+cls+'>';lbl.style.display='block';lbl.style.left=Math.max(4,r.left)+'px';lbl.style.top=Math.max(4,r.top-22)+'px';}};window.addEventListener('message',e=>{{if(e.data&&e.data.type==='hive-browser-pick'){{on=!!e.data.enabled;if(!on)hide();}}}},false);document.addEventListener('mousemove',e=>{{if(on)show(e.target);}},true);document.addEventListener('keydown',e=>{{if(on&&e.key==='Escape'){{on=false;hide();}}}},true);document.addEventListener('click',e=>{{if(!on)return;e.preventDefault();e.stopPropagation();e.stopImmediatePropagation();const el=cur||e.target;if(!el||el.nodeType!==1)return;const r=el.getBoundingClientRect();window.parent.postMessage({{type:'hive-element-picked',url:PAGE_URL,tag:el.tagName.toLowerCase(),id:el.id||'',classes:[...el.classList],selector:css(el),text:(el.innerText||el.textContent||'').trim().slice(0,400),html:(el.outerHTML||'').slice(0,1200),rect:{{x:Math.round(r.x),y:Math.round(r.y),w:Math.round(r.width),h:Math.round(r.height)}}}},'*');}},true);}})();</script>"#
    );
    let low = html.to_ascii_lowercase();
    let head_prefix = if low.contains("<base ") || low.contains("<base>") { err_hook } else { format!("<base href=\"{base_href}\">{err_hook}") };
    let mut out = if let Some(hpos) = low.find("<head") {
        if let Some(gt) = html[hpos..].find('>') { let ins = hpos + gt + 1; format!("{}{head_prefix}{}", &html[..ins], &html[ins..]) }
        else { format!("{head_prefix}{html}") }
    } else { format!("{head_prefix}{html}") };
    if let Some(bpos) = out.to_ascii_lowercase().rfind("</body>") { out.insert_str(bpos, &picker); } else { out.push_str(&picker); }
    out
}

/// `GET /api/browser/proxy?url=<encoded>`
pub(crate) fn handle_browser_proxy(hive: &Hive, req: &Req) -> Res {
    let raw_url = req.q("url").trim();
    if let Some(slug_raw) = raw_url.strip_prefix("/app/") {
        let slug = slug_raw.split(['?', '#', '/']).next().unwrap_or("").trim();
        let Some(row) = hive.db.get("select html from apps where slug=?", args!(slug)) else { return Res::err(404, "App not found."); };
        return Res::new(200, "text/html; charset=utf-8", inject_proxy_html(&s(&row["html"]), raw_url)).header("Cache-Control", "no-store");
    }
    if let Some(id_s) = raw_url.strip_prefix("/api/tasks/").and_then(|r| r.split('?').next()).and_then(|r| r.strip_suffix("/view")) {
        if let Ok(tid) = id_s.parse::<i64>() {
            let Some(row) = hive.db.get("select agent_id,updated,view_html,view_state from tasks where id=?", args!(tid)) else { return Res::err(404, "Task view not found."); };
            let html = crate::hive::catchup_view::custom_task_view(hive, &row);
            if html.trim().is_empty() { return Res::err(404, "Task has no interactive view."); }
            return Res::new(200, "text/html; charset=utf-8", inject_proxy_html(&html, raw_url)).header("Cache-Control", "no-store");
        }
    }
    let url = match validate_browser_url(raw_url) { Ok(u) => u, Err((code, msg)) => return Res::err(code, msg) };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let resp = match agent.get(&url).set("User-Agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) HiveBrowser/1.0").call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Res::err(502, &format!("Proxy fetch failed: {e}")),
    };
    let (status, final_url, ctype) = (resp.status(), resp.get_url().to_string(), resp.header("content-type").unwrap_or("text/html; charset=utf-8").to_string());
    let mut body = Vec::new();
    let _ = resp.into_reader().take(MAX_PROXY_BYTES).read_to_end(&mut body);
    if ctype.to_ascii_lowercase().contains("text/html") || ctype.to_ascii_lowercase().contains("application/xhtml") {
        return Res::new(status, "text/html; charset=utf-8", inject_proxy_html(&String::from_utf8_lossy(&body), &final_url)).header("Cache-Control", "no-store");
    }
    Res::new(status, &ctype, body).header("Cache-Control", "no-store")
}
