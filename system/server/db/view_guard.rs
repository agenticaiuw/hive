//! Pure-Rust DOM-structural Workspace gate (Bitter Lesson — zero keyword blocklists).
//! Grounded in SPECS.md & HCI/GenUI research (Shneiderman 1996, Nielsen 2008, Cowan 2001, Tufte 1983):
//! Workspaces must be genuine visual/media/direct-manipulation artifacts or live embeds, never flat prose reports.

const MAX_WORDS: usize = 140;
const MAX_BLOCK_WORDS: usize = 24;
const MIN_DENSITY_CHECK_WORDS: usize = 70;
const MAX_WORDS_PER_PRIMITIVE: usize = 40;

// @synthesis: Make Workspace prose/block/density numeric caps configurable via ViewDensityLimits and optional env overrides.
#[derive(Debug, Clone, Copy)]
pub struct ViewDensityLimits {
    pub max_words: usize,
    pub max_block_words: usize,
    pub min_density_check_words: usize,
    pub max_words_per_primitive: usize,
}

impl Default for ViewDensityLimits {
    fn default() -> Self {
        Self {
            max_words: MAX_WORDS,
            max_block_words: MAX_BLOCK_WORDS,
            min_density_check_words: MIN_DENSITY_CHECK_WORDS,
            max_words_per_primitive: MAX_WORDS_PER_PRIMITIVE,
        }
    }
}

impl ViewDensityLimits {
    /// Reads optional numeric overrides from environment (`0` disables a cap).
    pub fn from_env() -> Self {
        let mut l = Self::default();
        if let Some(v) = std::env::var("HIVE_VIEW_MAX_WORDS").ok().and_then(|x| x.trim().parse().ok()) { l.max_words = v; }
        if let Some(v) = std::env::var("HIVE_VIEW_MAX_BLOCK_WORDS").ok().and_then(|x| x.trim().parse().ok()) { l.max_block_words = v; }
        if let Some(v) = std::env::var("HIVE_VIEW_MAX_WORDS_PER_PRIMITIVE").ok().and_then(|x| x.trim().parse().ok()) { l.max_words_per_primitive = v; }
        l
    }
}

#[derive(Debug, Default)]
pub struct ViewMetrics { pub prose_words: usize, pub max_block_words: usize, pub primitives: usize, pub editable_textareas: usize, pub has_state_sync: bool }

fn words(s: &str) -> usize { s.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count() }

pub fn analyze_html(html: &str) -> ViewMetrics {
    let (mut m, bytes, len) = (ViewMetrics::default(), html.as_bytes(), html.len());
    let (mut i, mut in_js, mut in_css, mut det_d, mut svg_d, mut skip_d, mut svg_geom) = (0, false, false, 0usize, 0usize, 0usize, false);
    let (mut blocks, mut js) = (Vec::<usize>::new(), String::new());
    while i < len {
        if bytes[i] == b'<' {
            if html[i..].starts_with("<!--") { if let Some(e) = html[i + 4..].find("-->") { i += e + 7; continue; } break; }
            if let Some(end) = html[i + 1..].find('>') {
                let low = html[i + 1..i + 1 + end].to_ascii_lowercase();
                let t = low.trim();
                let (closing, rest) = t.strip_prefix('/').map_or((false, t), |r| (true, r.trim_start()));
                let name = &rest[..rest.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(rest.len())];
                let sc = t.ends_with('/');
                if in_js { if closing && name == "script" { in_js = false; } else { js.push('<'); js.push_str(&low); js.push('>'); } i += end + 2; continue; }
                if in_css { if closing && name == "style" { in_css = false; } i += end + 2; continue; }
                match name {
                    "script" if !closing && !sc => in_js = true,
                    "style" if !closing && !sc => in_css = true,
                    "details" => if closing { det_d = det_d.saturating_sub(1); } else if !sc { det_d += 1; },
                    "svg" => if closing { if svg_d == 1 && svg_geom { m.primitives += 2; } svg_d = svg_d.saturating_sub(1); if svg_d == 0 { svg_geom = false; } } else if !sc { if svg_d == 0 { svg_geom = false; } svg_d += 1; },
                    "code" | "pre" | "noscript" | "template" | "title" | "head" => if closing { skip_d = skip_d.saturating_sub(1); } else if !sc { skip_d += 1; },
                    "textarea" => {
                        if closing { skip_d = skip_d.saturating_sub(1); }
                        else if !sc { skip_d += 1; if !low.contains("readonly") && !low.contains("disabled") { m.editable_textareas += 1; m.primitives += 1; } }
                    }
                    "path" | "rect" | "circle" | "line" | "polygon" | "polyline" | "ellipse" if !closing && svg_d > 0 => svg_geom = true,
                    "img" | "audio" | "video" | "canvas" | "select" if !closing => m.primitives += 1,
                    "iframe" if !closing && (low.contains("127.0.0.1") || low.contains("localhost") || low.contains("/api/")) => m.primitives += 3,
                    "input" if !closing && ["range","checkbox","radio","color","number","date","time","search"].iter().any(|k| low.contains(&format!("type=\"{k}\"")) || low.contains(&format!("type='{k}'")) || low.contains(&format!("type={k}"))) => m.primitives += 1,
                    "p" | "li" | "blockquote" if det_d == 0 && svg_d == 0 && skip_d == 0 => { if closing { if let Some(w) = blocks.pop() { m.max_block_words = m.max_block_words.max(w); } } else if !sc { blocks.push(0); } }
                    _ => {}
                }
                if !closing && (low.contains("draggable=\"true\"") || low.contains("draggable='true'") || low.contains("hive-trim") || low.contains("hive-clip") || low.contains("hive-matrix")) { m.primitives += 1; }
                i += end + 2; continue;
            }
        }
        let next = html[i..].find('<').map(|p| i + p).unwrap_or(len);
        let chunk = &html[i..next];
        if in_js { js.push_str(&chunk.to_ascii_lowercase()); }
        else if !in_css && det_d == 0 && svg_d == 0 && skip_d == 0 {
            let w = words(chunk);
            if w > 0 { m.prose_words += w; if let Some(top) = blocks.last_mut() { *top += w; } }
        }
        i = next;
    }
    for w in blocks { m.max_block_words = m.max_block_words.max(w); }
    for v in ["hive.viz.graph", "hive.viz.timeline", "hive.viz.chart"] { m.primitives += js.matches(v).count() * 2; }
    for d in ["<img", "<audio", "<video", "<canvas", "getcontext('2d')", "getcontext(\"2d\")", "createelementns('http://www.w3.org/2000/svg'", "createelementns(\"http://www.w3.org/2000/svg\""] { if js.contains(d) { m.primitives += 1; } }
    m.has_state_sync = js.contains("hive.setstate") || js.contains("hive.action");
    m
}

pub fn is_clarify_only_view(html: &str) -> bool {
    let trimmed = html.trim();
    if trimmed.is_empty() { return false; }
    let low = trimmed.to_ascii_lowercase();
    let has_clarify = low.contains("hive.action")
        && (low.contains("kind:'clarify'") || low.contains("kind:\"clarify\"") || low.contains("kind: 'clarify'") || low.contains("kind: \"clarify\""));
    if !has_clarify { return false; }
    let m = analyze_html(trimmed);
    !(m.editable_textareas > 0 || low.contains("<iframe") || low.contains("<audio") || low.contains("<video") || low.contains("<canvas"))
}

use hive_rules::verifiers::{check_html_surface_with_policy, HtmlSurfacePolicy};
use serde_json::Value;

pub fn validate_outcome_html(html: &str) -> Result<(), String> {
    validate_outcome_html_with_policy(html, HtmlSurfacePolicy::default())
}

pub fn validate_outcome_html_with_rules(html: &str, rules: &[Value]) -> Result<(), String> {
    validate_outcome_html_with_policy(html, HtmlSurfacePolicy::from_rules(rules))
}

pub fn validate_outcome_html_with_policy(html: &str, policy: HtmlSurfacePolicy) -> Result<(), String> {
    if html.trim().is_empty() { return Ok(()); }
    let low = html.to_ascii_lowercase();
    if low.contains("<script") && (low.contains("src=\"http") || low.contains("src='http")) || (low.contains("<link") && (low.contains("href=\"http") || low.contains("href='http"))) {
        return Err("Outcome HTML rejected: external CDN scripts/stylesheets are blocked by Hive's offline sandbox (`default-src 'none'`). Use inline JS/CSS.".into());
    }
    let errs = check_html_surface_with_policy(html, policy);
    if !errs.is_empty() {
        return Err(format!("Outcome HTML rejected: {}", errs.join(" ")));
    }
    Ok(())
}

pub fn validate_task_view(html: &str) -> Result<(), String> {
    validate_task_view_with_policy(html, HtmlSurfacePolicy::default())
}

pub fn validate_task_view_with_rules(html: &str, rules: &[Value]) -> Result<(), String> {
    validate_task_view_with_policy(html, HtmlSurfacePolicy::from_rules(rules))
}

pub fn validate_task_view_with_policy(html: &str, policy: HtmlSurfacePolicy) -> Result<(), String> {
    validate_task_view_with_limits(html, policy, ViewDensityLimits::from_env())
}

pub fn validate_task_view_with_limits(html: &str, policy: HtmlSurfacePolicy, limits: ViewDensityLimits) -> Result<(), String> {
    if html.trim().is_empty() { return Ok(()); }
    let low = html.to_ascii_lowercase();
    if low.contains("<script") && (low.contains("src=\"http") || low.contains("src='http")) || (low.contains("<link") && (low.contains("href=\"http") || low.contains("href='http"))) {
        return Err("Workspace rejected: external CDN scripts/stylesheets are blocked by Hive's offline sandbox (`default-src 'none'`). Use inline JS/CSS, inline <svg>/<canvas>, or `hive.viz.{graph,timeline,chart}`.".into());
    }
    let errs = check_html_surface_with_policy(html, policy);
    if !errs.is_empty() {
        return Err(format!("Workspace rejected: {}", errs.join(" ")));
    }
    for tag in ["script", "style", "svg"] {
        let (o, c) = (low.matches(&format!("<{tag}")).count(), low.matches(&format!("</{tag}>")).count());
        if o != c { return Err(format!("Workspace rejected: mismatched <{tag}> tags ({o} open vs {c} close). Fix markup and republish.")); }
    }
    let m = analyze_html(html);
    if m.primitives == 0 {
        return Err("Workspace rejected: 0 visual, media, or direct-manipulation primitives (looks like a static text report). Workspaces are for visual artifacts (images/audio/video, interactive SVG/Canvas/hive.viz diagrams, manipulation controls, or a localhost embed) — put task status in `end_tasks`, or omit `task_view` when this task has no visual artifact.".into());
    }
    if limits.max_words > 0 && m.prose_words > limits.max_words {
        return Err(format!("Workspace rejected: too text-heavy ({} uncollapsed words, limit {}). Keep the canvas visual and move explanations/specs into `<details>` or Tasks `outcome`.", m.prose_words, limits.max_words));
    }
    if limits.max_block_words > 0 && m.max_block_words > limits.max_block_words {
        return Err(format!("Workspace rejected: uncollapsed paragraph/bullet has {} words (limit {}). Keep visible labels crisp (1–2 lines) and tuck details into `<details>`.", m.max_block_words, limits.max_block_words));
    }
    if limits.max_words_per_primitive > 0 && m.prose_words > limits.min_density_check_words && m.prose_words > m.primitives * limits.max_words_per_primitive {
        return Err(format!("Workspace rejected: low visual-to-text density ({} uncollapsed words across {} visual/control primitive(s)). Show the artifact visually or defer prose to `<details>` / Tasks.", m.prose_words, m.primitives));
    }
    if m.editable_textareas > 0 && !m.has_state_sync {
        return Err("Workspace rejected: editable <textarea> has no `hive.setState` / `hive.action` wiring. Persist edits via `hive.setState(...)` and show a clear `Saves to draft` / `Saved ✓` badge so the owner knows edits carry into the final submission (or mark `readonly` if copy-only).".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visual_artifacts_and_details_pass_while_prose_reports_fail() {
        assert!(validate_task_view("").is_ok());
        assert!(validate_task_view(r#"<h2>Pick Thumbnail</h2><img src="/api/files/1"><img src="/api/files/2"><audio controls src="/api/files/3"></audio>"#).is_ok());
        let with_det = format!(r#"<svg><rect width="40" height="20"/><path d="M0 0 L10 10"/></svg><details><summary>Specs</summary><p>{}</p></details>"#, "technical spec detail ".repeat(80));
        assert!(validate_task_view(&with_det).is_ok());
        assert!(validate_task_view(r#"<h2>Status Report</h2><p>Finished backend migration.</p><button>Refresh</button>"#).unwrap_err().contains("0 visual"));
        let long_li = format!(r#"<svg><rect width="10" height="10"/></svg><ul><li>{}</li></ul>"#, "verbose bullet explanation text ".repeat(15));
        assert!(validate_task_view(&long_li).unwrap_err().contains("paragraph/bullet"));
        let wall = format!(r#"<svg><rect width="10" height="10"/></svg>{}"#, (0..30).map(|i| format!("<p>Short status summary item {i} with filler prose words.</p>")).collect::<String>());
        assert!(validate_task_view(&wall).unwrap_err().contains("too text-heavy"));
        assert!(validate_task_view(r#"<img src="/api/files/1"><textarea>Draft text</textarea>"#).unwrap_err().contains("hive.setState"));
        assert!(validate_task_view(r#"<img src="/api/files/1"><textarea id="d">Draft text</textarea><script>d.oninput=()=>hive.setState({desc:d.value});</script>"#).is_ok());
        assert!(is_clarify_only_view(r#"<svg><rect width="20" height="20"/></svg><button onclick="hive.action({ kind: 'clarify', choice: 'A' })">Choose A</button>"#));
        assert!(!is_clarify_only_view(r#"<svg><rect width="20" height="20"/></svg><textarea id="d"></textarea><button onclick="hive.action({ kind: 'clarify', choice: 'A' })">Choose A</button>"#));
        assert!(!is_clarify_only_view(r#"<svg><rect width="20" height="20"/></svg><button onclick="hive.action({ kind: 'save' })">Save</button>"#));
    }

    #[test]
    fn html_validation_defaults_to_universal_safety_and_enforces_active_user_aesthetic_rules() {
        let light_select = r#"<style>@media (prefers-color-scheme: light){} body{background:#ffffff;color:#f5c542}</style><img src="/api/files/1"><select><option>A</option></select><p>Alpha · Beta</p>"#;
        assert!(validate_outcome_html(light_select).is_ok(), "default outcome HTML must allow light mode & <select>");
        assert!(validate_task_view(light_select).is_ok(), "default task view must allow light mode & <select>");
        assert!(validate_outcome_html(r#"<a href="javascript:alert(1)">bad</a>"#).is_err());
        assert!(validate_outcome_html(r#"<script src="https://cdn.example.com/app.js"></script>"#).is_err());

        let dark_rule = vec![serde_json::json!({"id": 1, "active": 1, "text": "Maintain dark-mode only UI, no light mode"})];
        assert!(validate_outcome_html_with_rules(light_select, &dark_rule).unwrap_err().contains("dark-mode"));
        assert!(validate_task_view_with_rules(light_select, &dark_rule).unwrap_err().contains("dark-mode"));

        let dropdown_rule = vec![serde_json::json!({"id": 2, "active": 1, "text": "Never use default OS dropdowns or <select>"})];
        assert!(validate_outcome_html_with_rules(light_select, &dropdown_rule).unwrap_err().contains("<select>"));
        assert!(validate_task_view_with_rules(light_select, &dropdown_rule).unwrap_err().contains("<select>"));
    }

    #[test]
    fn view_density_limits_support_opt_out_and_custom_caps() {
        let long_li = format!(r#"<svg><rect width="10" height="10"/></svg><ul><li>{}</li></ul>"#, "verbose bullet explanation text ".repeat(15));
        assert!(validate_task_view_with_limits(&long_li, HtmlSurfacePolicy::default(), ViewDensityLimits::default()).is_err());
        let relaxed = ViewDensityLimits { max_words: 0, max_block_words: 0, min_density_check_words: 70, max_words_per_primitive: 0 };
        assert!(validate_task_view_with_limits(&long_li, HtmlSurfacePolicy::default(), relaxed).is_ok());
    }
}
