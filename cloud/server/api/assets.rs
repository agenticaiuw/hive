//! Embedded dashboard shell and static web assets.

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
        ["calm-rail-v5-tabs.js"] => js(include_str!("../../../product-design/web/calm-rail-v5-tabs.js")),
        ["calm-rail-v5-timeline.js"] => js(include_str!("../../../product-design/web/calm-rail-v5-timeline.js")),
        ["composer-inline.js"] => js(include_str!("../../../product-design/web/composer-inline.js")),
        ["trace-craft.js"] => js(include_str!("../../../product-design/web/trace-craft.js")),
        ["calm-rail-v5.css"] => css(include_str!("../../../product-design/web/calm-rail-v5.css")),
        ["icon.png"] | ["favicon.ico"] => cached("image/png", ICON, "public, max-age=86400"),
        ["manifest.json"] => cached("application/manifest+json", MANIFEST.as_bytes(), "public, max-age=3600"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_web_js_and_css_asset_imported_by_dashboard_is_served() {
        let web_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product-design/web");
        let dummy = Req { method: "GET".into(), path: "/".into(), query: Default::default(), headers: Default::default(), body: vec![], peer: "127.0.0.1".into() };
        let mut required = std::collections::BTreeSet::new();
        for name in ["index.html", "chat.js", "panels.js", "calm-rail-v5.js", "calm-rail-v5-model.js", "calm-rail-v5-right-panel.js", "calm-rail-v5-tabs.js", "calm-rail-v5-timeline.js", "composer-inline.js", "trace-craft.js"] {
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
