//! Embedded dashboard shell, static web assets, and live-workspace HTML wrappers.

use crate::http::{Req, Res};

const DASHBOARD: &str = include_str!("../../../product-design/web/index.html");
const ICON: &[u8] = include_bytes!("../../../product-design/icon.png");
const MANIFEST: &str = r##"{"name":"Hive","short_name":"Hive","start_url":"./","display":"standalone","background_color":"#14110f","theme_color":"#14110f","icons":[{"src":"icon.png","sizes":"180x180","type":"image/png"}]}"##;

/// Serves the embedded dashboard shell and static web assets (`GET` only); `None` falls through to the router.
pub(super) fn serve(req: &Req, method: &str, parts: &[&str]) -> Option<Res> {
    if method != "GET" { return None; }
    let cached = |ctype: &str, bytes: &[u8], cc: &str| -> Res {
        let h = bytes.iter().fold(0xcbf29ce484222325u64, |a, &b| (a ^ b as u64).wrapping_mul(0x100000001b3));
        let etag = format!("\"s-{h:016x}\"");
        if req.headers.get("if-none-match").is_some_and(|v| v.trim() == etag) {
            return Res::new(304, ctype, "").header("ETag", &etag).header("Cache-Control", cc);
        }
        Res::new(200, ctype, bytes).header("ETag", &etag).header("Cache-Control", cc)
    };
    let js = |src: &str| cached("text/javascript", src.as_bytes(), "no-cache");
    let css = |src: &str| cached("text/css; charset=utf-8", src.as_bytes(), "no-cache");
    Some(match parts {
        [""] => cached("text/html; charset=utf-8", DASHBOARD.as_bytes(), "no-cache"),
        ["inter.woff2"] => cached("font/woff2", include_bytes!("../../../product-design/inter.woff2").as_slice(), "public, max-age=604800")
            .header("Access-Control-Allow-Origin", "*"),
        ["chat.js"] => js(include_str!("../../../product-design/web/chat.js")),
        ["panels.js"] => js(include_str!("../../../product-design/web/panels.js")),
        ["app.css"] => css(include_str!("../../../product-design/web/app.css")),
        ["calm-rail-v5.js"] => js(include_str!("../../../product-design/web/calm-rail-v5.js")),
        ["calm-rail-v5-model.js"] => js(include_str!("../../../product-design/web/calm-rail-v5-model.js")),
        ["calm-rail-v5-right-panel.js"] => js(include_str!("../../../product-design/web/calm-rail-v5-right-panel.js")),
        ["composer-inline.js"] => js(include_str!("../../../product-design/web/composer-inline.js")),
        ["calm-rail-v5.css"] => css(include_str!("../../../product-design/web/calm-rail-v5.css")),
        ["icon.png"] | ["favicon.ico"] => cached("image/png", ICON, "public, max-age=86400"),
        ["manifest.json"] => cached("application/manifest+json", MANIFEST.as_bytes(), "public, max-age=3600"),
        _ => return None,
    })
}

pub(crate) fn wrap_live_dashboard_url(raw_url: &str, plan_html: &str) -> Result<String, String> {
    let ok = raw_url.starts_with("http://127.0.0.1:") || raw_url.starts_with("http://localhost:");
    if !ok || raw_url.contains('"') || raw_url.contains('<') || raw_url.contains('\'') || raw_url.contains('\n') {
        return Err("Live Workspace url must be a safe localhost URL (http://127.0.0.1:<port> or http://localhost:<port>).".into());
    }
    let has_plan = !plan_html.trim().is_empty();
    let label = raw_url.trim_start_matches("http://");
    let tabs = if has_plan { format!("<button class=\"on\" data-t=\"live\">Live App ({label})</button><button data-t=\"plan\">Agent Plan</button>") } else { format!("<span class=\"lbl\">Live App · {label}</span>") };
    let plan_div = if has_plan { format!("<div id=\"lp-plan\" hidden>{plan_html}</div>") } else { String::new() };
    Ok(format!(
        "<style>body{{margin:0!important;padding:0!important;overflow:hidden}}.lp-bar{{display:flex;align-items:center;gap:8px;padding:7px 12px;border-bottom:1px solid #2d2924;background:#181512;font:500 12.5px/1.3 Inter,-apple-system,sans-serif}}.lp-bar button,.lp-bar a{{cursor:pointer;border:1px solid #2d2924;background:transparent;color:#b5ada2;border-radius:99px;padding:4px 11px;font:inherit;text-decoration:none}}.lp-bar button.on{{background:#2f2a25;color:#f6f1e6;border-color:#48413a}}.lp-bar .lbl{{color:#f6f1e6;font-weight:600}}.lp-bar .end{{margin-left:auto}}#lp-live{{width:100%;height:calc(100vh - 42px);min-height:540px;border:0;background:#14110f;display:block}}</style><div class=\"lp-bar\">{tabs}<button type=\"button\" class=\"end\" id=\"lp-rel\">Reload</button><a href=\"{raw_url}\" target=\"_blank\" rel=\"noopener\">Open ↗</a></div><iframe id=\"lp-live\" src=\"{raw_url}\" allow=\"microphone; camera; clipboard-read; clipboard-write; fullscreen; display-capture\" allowfullscreen></iframe>{plan_div}<script>document.getElementById('lp-rel').onclick=()=>{{const f=document.getElementById('lp-live');if(f)f.src=f.src;}};document.querySelectorAll('.lp-bar button[data-t]').forEach(b=>b.onclick=()=>{{document.querySelectorAll('.lp-bar button[data-t]').forEach(x=>x.classList.toggle('on',x===b));const live=b.dataset.t==='live';document.getElementById('lp-live').style.display=live?'block':'none';const p=document.getElementById('lp-plan');if(p)p.hidden=live;}});</script>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_web_js_and_css_asset_imported_by_dashboard_is_served() {
        let web_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product-design/web");
        let dummy = Req { method: "GET".into(), path: "/".into(), query: Default::default(), headers: Default::default(), body: vec![], peer: "127.0.0.1".into() };
        let mut required = std::collections::BTreeSet::new();
        for name in ["index.html", "chat.js", "panels.js", "calm-rail-v5.js", "calm-rail-v5-model.js", "calm-rail-v5-right-panel.js", "composer-inline.js"] {
            let src = std::fs::read_to_string(web_dir.join(name)).expect(name);
            for pat in ["'./", "\"./", "href=\""] {
                let mut rest = src.as_str();
                while let Some(i) = rest.find(pat) {
                    rest = &rest[i + pat.len()..];
                    let end = rest.find(['\'', '"']).unwrap_or(0);
                    let f = &rest[..end];
                    if (f.ends_with(".js") || f.ends_with(".css")) && !f.contains('/') {
                        required.insert(f.to_string());
                    }
                }
            }
        }
        assert!(required.contains("composer-inline.js"), "expected composer-inline.js in web imports");
        for asset in required {
            let res = serve(&dummy, "GET", &[asset.as_str()]);
            assert!(res.as_ref().is_some_and(|r| r.status == 200 && !r.body.is_empty()), "web asset {asset} must be registered in cloud/server/api/assets.rs");
        }
    }
}
