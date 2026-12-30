use super::repo_rules::compile_verifier_for_rule;
use serde_json::Value;

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.trim().strip_prefix('#').filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    match h.len() {
        3 => Some((u8::from_str_radix(&h[0..1], 16).ok()? * 17, u8::from_str_radix(&h[1..2], 16).ok()? * 17, u8::from_str_radix(&h[2..3], 16).ok()? * 17)),
        6 | 8 => Some((u8::from_str_radix(&h[0..2], 16).ok()?, u8::from_str_radix(&h[2..4], 16).ok()?, u8::from_str_radix(&h[4..6], 16).ok()?)),
        _ => None,
    }
}

/// WCAG 2.1 relative luminance in `[0.0, 1.0]` for `#rgb` / `#rrggbb`.
pub fn hex_relative_luminance(hex: &str) -> Option<f64> {
    let (r, g, b) = parse_hex_rgb(hex)?;
    let lin = |c: u8| { let v = c as f64 / 255.0; if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
    Some(0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b))
}

fn scan_hex_tokens(s: &str) -> Vec<&str> {
    let (mut out, bytes, mut i) = (Vec::new(), s.as_bytes(), 0);
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() { i += 1; }
            if matches!(i - start - 1, 3 | 6 | 8) { out.push(&s[start..i]); }
        } else { i += 1; }
    }
    out
}

/// Opt-in visual/aesthetic surface checks derived from active user rules.
/// Default enforces universal structural/CSP/XSS hygiene only (zero forced visual taste).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HtmlSurfacePolicy { pub dark_mode_only: bool, pub no_native_dropdown: bool, pub no_middle_dot: bool }

impl HtmlSurfacePolicy {
    /// Derives opt-in HTML visual checks from active user rules.
    pub fn from_rules(rules: &[Value]) -> Self {
        let mut p = Self::default();
        for r in rules {
            if r["noisy"] == true || r["active"].as_i64() == Some(0) { continue; }
            let ek = crate::rules::rule_when_obj(r).and_then(|o| o.get("check").and_then(|c| c.get("kind")).and_then(Value::as_str).map(str::to_string)).or_else(|| r["verifier_kind"].as_str().map(str::to_string)).unwrap_or_default();
            let kind = if !matches!(ek.trim(), "" | "rubric" | "guide" | "none") { ek.trim().to_ascii_lowercase() } else { r["text"].as_str().and_then(compile_verifier_for_rule).map(|(k, _)| k.to_string()).unwrap_or_default() };
            match kind.as_str() { "css_dark_mode" => p.dark_mode_only = true, "no_native_dropdown" => p.no_native_dropdown = true, _ => {} }
            if let Some(chk) = crate::rules::compiler::compile_single_rule_check(r) {
                match chk.kind {
                    crate::rules::compiler::CompiledCheckKind::DiffBan { ref literals, .. } => {
                        if literals.iter().any(|l| l.contains('·')) { p.no_middle_dot = true; }
                    }
                    crate::rules::compiler::CompiledCheckKind::DomAssert { ref forbidden_tags, ref forbidden_css, .. } => {
                        if forbidden_tags.iter().any(|t| t.to_ascii_lowercase().contains("<select")) { p.no_native_dropdown = true; }
                        if forbidden_css.iter().any(|c| { let cl = c.to_ascii_lowercase(); cl.contains("prefers-color-scheme") && cl.contains("light") }) { p.dark_mode_only = true; }
                    }
                    _ => {}
                }
            }
        }
        p
    }
}

fn attr_has_unsafe_uri(tlow: &str) -> bool {
    for attr in ["href=", "src=", "action=", "formaction="] {
        let mut pos = 0;
        while let Some(rel) = tlow[pos..].find(attr) {
            let a = tlow[pos + rel + attr.len()..].trim_start().trim_start_matches(['"', '\'']).trim_start();
            if a.starts_with("javascript:") || a.starts_with("vbscript:") || a.starts_with("data:text/html") { return true; }
            pos += rel + attr.len();
        }
    }
    false
}

/// Universal HTML safety & hygiene verifier (default policy: CSP/XSS & structural safety only).
pub fn check_html_surface(html: &str) -> Vec<String> { check_html_surface_with_policy(html, HtmlSurfacePolicy::default()) }

/// Evaluates universal HTML safety hygiene plus any opt-in aesthetic checks enabled in `policy`.
pub fn check_html_surface_with_policy(html: &str, policy: HtmlSurfacePolicy) -> Vec<String> {
    if html.trim().is_empty() { return vec![]; }
    let (mut errs, low) = (Vec::new(), html.to_ascii_lowercase());
    let has_exempt = low.contains("@rule-exempt:");
    if policy.dark_mode_only && (low.contains("prefers-color-scheme: light") || low.contains("prefers-color-scheme:light")) { errs.push("Light-mode media query (`prefers-color-scheme: light`) violates active dark-mode rule.".into()); }
    if policy.no_native_dropdown && low.contains("<select") && !has_exempt { errs.push("Raw `<select>` dropdown detected; use a custom popover dropdown per active UI rule.".into()); }
    let (mut i, bytes, len) = (0usize, html.as_bytes(), html.len());
    let (mut in_style, mut in_script, mut in_code, mut light_bg_hit, mut middot_hit, mut unsafe_uri, mut base_tag, mut ext_cdn) = (false, false, false, Option::<String>::None, false, false, false, false);
    let check_css_chunk = |chunk: &str, light_bg_hit: &mut Option<String>| {
        if policy.dark_mode_only && light_bg_hit.is_none() {
            let clow = chunk.to_ascii_lowercase();
            for prop in ["background:", "background-color:"] {
                let mut pos = 0;
                while let Some(idx) = clow[pos..].find(prop) {
                    let val = chunk[pos + idx + prop.len()..].split([';', '}']).next().unwrap_or("");
                    if let Some(hx) = scan_hex_tokens(val).into_iter().find(|h| hex_relative_luminance(h).is_some_and(|lum| lum > 0.35)) { *light_bg_hit = Some(hx.to_string()); break; }
                    pos += idx + prop.len();
                }
                if light_bg_hit.is_some() { break; }
            }
        }
    };
    while i < len {
        if bytes[i] == b'<' {
            if html[i..].starts_with("<!--") { if let Some(e) = html[i + 4..].find("-->") { i += e + 7; continue; } break; }
            if let Some(end) = html[i + 1..].find('>') {
                let raw_tag = &html[i + 1..i + 1 + end];
                let tlow = raw_tag.trim().to_ascii_lowercase();
                let (closing, rest) = tlow.strip_prefix('/').map_or((false, tlow.as_str()), |r| (true, r.trim_start()));
                let name = &rest[..rest.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(rest.len())];
                let sc = tlow.ends_with('/');
                if !closing && !in_script && !in_style {
                    if !unsafe_uri && attr_has_unsafe_uri(&tlow) { unsafe_uri = true; }
                    if name == "base" { base_tag = true; }
                    if !ext_cdn && ((name == "script" && (tlow.contains("src=\"http") || tlow.contains("src='http") || tlow.contains("src=\"//") || tlow.contains("src='//"))) || (name == "link" && (tlow.contains("href=\"http") || tlow.contains("href='http") || tlow.contains("href=\"//") || tlow.contains("href='//")))) { ext_cdn = true; }
                    if policy.dark_mode_only { if let Some(sp) = tlow.find("style=") { check_css_chunk(&raw_tag[sp..], &mut light_bg_hit); } }
                }
                match name { "style" if !sc => in_style = !closing, "script" if !sc => in_script = !closing, "code" | "pre" if !sc => in_code = !closing, _ => {} }
                i += end + 2; continue;
            }
        }
        let next = html[i..].find('<').map(|p| i + p).unwrap_or(len);
        let chunk = &html[i..next];
        if in_style && policy.dark_mode_only { check_css_chunk(chunk, &mut light_bg_hit); }
        else if policy.no_middle_dot && !in_script && !in_code && !middot_hit && chunk.contains(" · ") { middot_hit = true; }
        i = next;
    }
    if ext_cdn { errs.push("External CDN scripts/stylesheets are blocked by the offline sandbox (`default-src 'none'`). Use inline JS/CSS.".into()); }
    if unsafe_uri { errs.push("Unsafe inline URI protocol (`javascript:` / `vbscript:` / `data:text/html`) is blocked for XSS safety.".into()); }
    if base_tag { errs.push("`<base>` tags are blocked in sandboxed HTML surfaces.".into()); }
    if in_script { errs.push("Unclosed `<script>` tag detected; fix malformed HTML markup.".into()); }
    if in_style { errs.push("Unclosed `<style>` tag detected; fix malformed HTML markup.".into()); }
    if let Some(hx) = light_bg_hit { errs.push(format!("Light background color `{hx}` violates active dark-mode surface luminance rule.")); }
    if middot_hit && !has_exempt { errs.push("Middle-dot (` · `) UI separator detected in visible text; separate distinct labels with spacing or grouping.".into()); }
    errs
}
