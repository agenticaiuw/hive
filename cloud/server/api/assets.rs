//! Embedded shared Svelte 5 dashboard bundle and static web assets.

use crate::http::{Req, Res};

const DASHBOARD: &str = include_str!("../../../product-design/app/dist/index.html");
const APP_JS: &str = include_str!("../../../product-design/app/dist/assets/app.js");
const STYLE_CSS: &str = include_str!("../../../product-design/app/dist/assets/style.css");
const INTER_WOFF2: &[u8] = include_bytes!("../../../product-design/inter.woff2");
const ICON: &[u8] = include_bytes!("../../../product-design/icon.png");
const MANIFEST: &str = r##"{"name":"Hive","short_name":"Hive","start_url":"./","display":"standalone","background_color":"#0e0f12","theme_color":"#0e0f12","icons":[{"src":"icon.png","sizes":"180x180","type":"image/png"}]}"##;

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
    Some(match parts {
        [""] => cached("text/html; charset=utf-8", DASHBOARD.as_bytes(), "no-cache"),
        ["assets", "app.js"] => cached("text/javascript; charset=utf-8", APP_JS.as_bytes(), "no-cache"),
        ["assets", "style.css"] => cached("text/css; charset=utf-8", STYLE_CSS.as_bytes(), "no-cache"),
        ["assets", "inter.woff2"] | ["inter.woff2"] => cached("font/woff2", INTER_WOFF2, "public, max-age=604800")
            .header("Access-Control-Allow-Origin", "*"),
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
        let dummy = Req { method: "GET".into(), path: "/".into(), query: Default::default(), headers: Default::default(), body: vec![], peer: "127.0.0.1".into() };
        let mut required = std::collections::BTreeSet::new();
        for attr in ["src=\"./assets/", "href=\"./assets/", "src='./assets/", "href='./assets/"] {
            let mut rest = DASHBOARD;
            while let Some(i) = rest.find(attr) {
                rest = &rest[i + attr.len()..];
                let end = rest.find(['"', '\'']).unwrap_or(0);
                let asset = &rest[..end];
                if !asset.is_empty() {
                    required.insert(format!("assets/{asset}"));
                }
            }
        }
        assert!(required.contains("assets/app.js"), "expected ./assets/app.js in built dist/index.html");
        assert!(required.contains("assets/style.css"), "expected ./assets/style.css in built dist/index.html");
        let root = serve(&dummy, "GET", &[""]);
        assert!(root.as_ref().is_some_and(|r| r.status == 200 && !r.body.is_empty()), "root / must serve dist/index.html");
        for asset in required {
            let segs: Vec<&str> = asset.split('/').collect();
            let res = serve(&dummy, "GET", &segs);
            assert!(res.as_ref().is_some_and(|r| r.status == 200 && !r.body.is_empty()), "dashboard asset {asset} must be registered in cloud/server/api/assets.rs");
        }
        for route in [
            &["assets", "inter.woff2"][..],
            &["inter.woff2"][..],
            &["icon.png"][..],
            &["favicon.ico"][..],
            &["manifest.json"][..],
        ] {
            let res = serve(&dummy, "GET", route);
            assert!(res.as_ref().is_some_and(|r| r.status == 200 && !r.body.is_empty()), "static asset {:?} must return HTTP 200 with non-empty body", route);
        }
    }
}
