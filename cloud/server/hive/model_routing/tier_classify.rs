//! Principled routing-tier classification for subagents and top-level tasks.
use hive_protocol::str_val as s;
use serde_json::Value;

/// Principled routing tier: fast catalog tier for read-only scans, phone/GUI loops, bulk scraping, and simple bounded UI/CSS/copy tweaks; `FullRigor` for complex engineering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutingTier { FullRigor, FastReadOnlyScan, FastDeviceControl, FastBulkScrape, FastBoundedUiWrite }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdaptiveRoute { pub tier: RoutingTier, pub provider: String, pub model: String, pub effort: String, pub reason: &'static str }

const HIGH_RIGOR_ROLES: &[&str] = &["coder", "coding", "engineer", "developer", "implementer", "implementation", "architect", "architecture", "debugger", "debugging", "verifier", "verification", "reviewer", "review", "tester", "testing", "writer", "editor", "builder", "security", "fix", "patch", "refactor", "migration", "deploy", "deployment"];
const HIGH_RIGOR_TOKENS: &[&str] = &["implement", "implementation", "implementing", "edit", "editing", "modify", "modifying", "modification", "mutate", "mutating", "write", "writing", "rewrite", "rewriting", "patch", "patching", "refactor", "refactoring", "migrate", "migration", "migrating", "fix", "fixing", "hotfix", "bugfix", "coding", "deploy", "deploying", "deployment", "release", "releasing", "commit", "committing", "push", "pushing", "architect", "architecture", "architectural", "design", "redesign", "rfc", "debug", "debugging", "debugger", "diagnose", "diagnosis", "rootcause", "crash", "deadlock", "race", "regression", "bisect", "repro", "reproduce", "verify", "verifying", "verification", "verifier", "validate", "validation", "test", "tests", "testing", "unittest", "e2e", "review", "reviewing", "reviewer", "security", "vulnerability", "vulnerabilities", "exploit", "cve", "pentest", "compliance", "correctness", "proof", "prove", "formal", "benchmark", "benchmarks"];
const HIGH_RIGOR_PHRASES: &[&str] = &["root cause", "code review", "pr review", "pull request", "security audit", "architecture review", "write code", "edit file", "edit files", "fix bug", "make changes", "apply patch"];
const CODE_RIGOR_EXTRA_PHRASES: &[&str] = &["source code", "unit test", "cargo test", "build error", "compile error", "type error"];
const CODE_RIGOR_EXTRA_TOKENS: &[&str] = &["compiler", "compile", "compiling", "backend", "frontend", "cargo", "rustc", "svelte", "sveltekit", "typescript", "javascript", "python", "swift", "rust", "sql", "sqlite", "endpoint", "endpoints", "codebase", "schema"];
const NON_CODE_RIGOR_WORDS: &[&str] = &["test", "tests", "testing", "verify", "verifying", "verification", "verifier", "validate", "validation", "write", "writing", "design", "push", "pushing", "release", "releasing", "check", "benchmark", "benchmarks", "e2e", "fix", "fixing"];
const DEVICE_CONTROL_ROLES: &[&str] = &["phone", "phone_control", "device_control", "gui", "gui_automation", "ui_automation", "browser_automation", "mobile_control"];
const DEVICE_CONTROL_PHRASES: &[&str] = &["phone_", "phone control", "phone-control", "iphone", "ipad", "screen recording", "screen-recording", "record video", "record screen", "mac_input", "windows_input", "browser_click", "browser_type", "browser_scroll", "browser_open", "browser_navigate", "browser_screenshot", "gui control", "gui automation", "ui automation", "tap loop", "tapping loop"];
const DEVICE_CONTROL_TOKENS: &[&str] = &["iphone", "ipad", "gui", "tap", "tapping", "swipe", "swiping", "screenrecord"];
pub(super) const SIMPLE_DEVICE_LOOP_TERMS: &[&str] = &["phone_screenshot", "screenshot", "tap", "tapping", "swipe", "swiping", "screen recording", "screen-recording", "record video", "record screen", "phone_open_app", "phone_unlock"];
const FAST_SCAN_ROLES: &[&str] = &["read_only", "read-only", "readonly", "research", "researcher", "lookup", "triage", "scan", "scanner", "explorer", "scout", "index", "catalog"];
const FAST_SCAN_KINDS: &[&str] = &["read_only", "read-only", "readonly", "research", "lookup", "triage", "scan", "audit", "inventory", "index", "summary", "summarize", "classify", "extract", "metadata"];
const DATA_OUTPUT_EXTS: &[&str] = &[".json", ".jsonl", ".ndjson", ".csv", ".tsv", ".txt", ".xml", ".yaml", ".yml", ".md", ".parquet", ".xlsx", ".xls", ".sqlite", ".db", ".log"];
const PROJECT_CONFIG_FILES: &[&str] = &["package.json", "package-lock.json", "tsconfig.json", "jsconfig.json", "composer.json", "manifest.json", "settings.json", "launch.json", "tasks.json", "project.json", "deno.json", "biome.json", "vercel.json", "netlify.json", "turbo.json", "nx.json", "cargo.toml", "pyproject.toml", "go.mod", "pubspec.yaml", "docker-compose.yml", "docker-compose.yaml"];

pub(super) fn is_unset_runtime(raw: &str) -> bool {
    matches!(raw.trim().to_ascii_lowercase().as_str(), "" | "auto" | "default")
}

fn is_data_file_path(tok: &str) -> bool {
    let low = tok.trim().to_ascii_lowercase();
    let base = low.rsplit(['/', '\\']).next().unwrap_or(&low);
    !PROJECT_CONFIG_FILES.contains(&base) && !base.starts_with(".eslint") && !base.starts_with(".prettier") && DATA_OUTPUT_EXTS.iter().any(|ext| base.ends_with(ext) && base.len() > ext.len())
}

fn is_data_output_write(tok: &str) -> bool {
    let low = tok.trim().to_ascii_lowercase();
    low.is_empty() || ["device:", "account:", "phone:", "browser:", "app:", "ui:", "session:", "data:", "output:"].iter().any(|p| low.starts_with(p)) || is_data_file_path(&low)
}

fn has_non_data_writes(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => a.iter().any(|v| v.as_str().map(|x| !is_data_output_write(x)).unwrap_or(!v.is_null())),
        Value::String(st) => match st.trim() { "" | "[]" => false, t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_non_data_writes(&v)).unwrap_or(true), t => !is_data_output_write(t) },
        _ => true,
    }
}

fn has_data_file_writes(val: &Value) -> bool {
    match val {
        Value::Array(a) => a.iter().any(|v| v.as_str().is_some_and(is_data_file_path)),
        Value::String(st) => match st.trim() { "" | "[]" => false, t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_data_file_writes(&v)).unwrap_or(false), t => is_data_file_path(t) },
        _ => false,
    }
}

fn is_coding_or_rigor_intent_opts(role: &str, kind: &str, combined: &str, for_scrape: bool) -> bool {
    let has_code_ext = combined.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`' | ',' | ';')).any(|tok| {
        if for_scrape && (tok.starts_with("http://") || tok.starts_with("https://")) { return false; }
        let t = tok.trim_end_matches(['.', ':', '!', '?']);
        [".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".svelte", ".vue", ".swift", ".py", ".go", ".c", ".cpp", ".h", ".sql", ".toml", ".css", ".html", ".sh"].iter().any(|ext| t.ends_with(ext) && t.len() > ext.len())
    });
    let code_role = |r: &str| !matches!(r, "tester" | "testing" | "verifier" | "verification" | "extractor" | "scraper" | "crawler") && (HIGH_RIGOR_ROLES.contains(&r) || matches!(r, "compiler" | "backend" | "frontend"));
    code_role(role) || code_role(kind) || has_code_ext
        || HIGH_RIGOR_PHRASES.iter().chain(CODE_RIGOR_EXTRA_PHRASES).any(|p| combined.contains(p))
        || combined.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| !t.is_empty() && !(if for_scrape { matches!(t, "write" | "writing") } else { NON_CODE_RIGOR_WORDS.contains(&t) }) && (HIGH_RIGOR_TOKENS.contains(&t) || CODE_RIGOR_EXTRA_TOKENS.contains(&t)))
}

pub(super) fn spec_role_kind_text(spec: &Value) -> (String, String, String) {
    let (role, kind) = (s(&spec["role"]).trim().to_ascii_lowercase(), s(&spec["kind"]).trim().to_ascii_lowercase());
    let prompt = { let p = s(&spec["prompt"]); if p.trim().is_empty() { s(&spec["quote"]) } else { p } };
    (role.clone(), kind.clone(), format!("{role} {kind} {} {prompt}", s(&spec["title"])).to_ascii_lowercase())
}

pub fn is_bulk_scrape_intent(spec: &Value) -> bool {
    if spec["owner_override"] == true || spec["preserve_rigor"] == true || spec["full_rigor"] == true { return false; }
    let (role, kind, combined) = spec_role_kind_text(spec);
    if has_non_data_writes(&spec["writes"]) || is_coding_or_rigor_intent_opts(&role, &kind, &combined, true) { return false; }
    let toks: Vec<&str> = combined.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let has_scrape_stem = toks.iter().any(|t| t.starts_with("scrap") || t.starts_with("crawl") || t.starts_with("spider") || t.starts_with("harvest") || t.starts_with("paginat"));
    let has_batch_quant = toks.iter().any(|t| matches!(*t, "bulk" | "batch" | "all" | "every") || t.parse::<u32>().is_ok_and(|n| n >= 10));
    let has_extract_act = toks.iter().any(|t| t.starts_with("extract") || matches!(*t, "fetch" | "collect" | "download"));
    let has_data_target = has_data_file_writes(&spec["writes"]) || combined.contains("http://") || combined.contains("https://") || DATA_OUTPUT_EXTS.iter().any(|ext| combined.contains(ext));
    has_scrape_stem || (has_batch_quant && has_extract_act && has_data_target)
}

fn has_non_device_writes(val: &Value) -> bool {
    let is_tag = |tok: &str| ["device:", "account:", "phone:", "browser:", "app:", "ui:", "session:"].iter().any(|p| tok.trim().to_ascii_lowercase().starts_with(p));
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => a.iter().any(|v| v.as_str().map(|x| !x.trim().is_empty() && !is_tag(x)).unwrap_or(!v.is_null())),
        Value::String(st) => match st.trim() {
            "" | "[]" => false,
            t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_non_device_writes(&v)).unwrap_or(true),
            t => !is_tag(t),
        },
        _ => true,
    }
}

fn is_coding_or_rigor_intent(role: &str, kind: &str, combined: &str) -> bool {
    is_coding_or_rigor_intent_opts(role, kind, combined, false)
}

fn is_device_control_intent(spec: &Value, role: &str, kind: &str, combined: &str) -> bool {
    if DEVICE_CONTROL_ROLES.contains(&role) || DEVICE_CONTROL_ROLES.contains(&kind) || DEVICE_CONTROL_PHRASES.iter().any(|p| combined.contains(p))
        || combined.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| !t.is_empty() && DEVICE_CONTROL_TOKENS.contains(&t)) { return true; }
    let w_str = spec["writes"].to_string().to_ascii_lowercase();
    (w_str.contains("device:") || w_str.contains("phone:") || w_str.contains("browser:"))
        && ["screenshot", "record", "click", "type", "open", "unlock", "scroll", "navigate", "control", "tap", "swipe"].iter().any(|w| combined.contains(w))
}

fn has_non_empty_writes(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => a.iter().any(|v| v.as_str().map(|x| !x.trim().is_empty()).unwrap_or(!v.is_null())),
        Value::String(st) => match st.trim() { "" | "[]" => false, t if t.starts_with('[') => serde_json::from_str::<Value>(t).map(|v| has_non_empty_writes(&v)).unwrap_or(true), _ => true },
        _ => true,
    }
}

fn is_simple_ui_tweak_intent(spec: &Value, combined: &str) -> bool {
    const UI_CUES: &[&str] = &["align", "right-align", "left-align", "center", "spacing", "padding", "margin", "width", "cap ", "column", "default", "toggle", "button", "cta", "badge", "pill", "subtitle", "label", "copy", "logo", "icon", "svg", "favicon", "border", "color", "font", "css", "declutter", "hide", "remove stray", "rename"];
    const HARD_CUES: &[&str] = &["architect", "architecture", "compiler", "concurrency", "deadlock", "race", "migration", "schema", "sqlite", "database", "auth", "oauth", "security", "vulnerability", "encryption", "crypto", "kernel", "ffmpeg", "training", "pytorch", "onnx", "model", "shader", "protocol", "scheduler", "failover", "refactor", "consolidat", "restructur", "backend", "endpoint", "api/"];
    let has_ui = UI_CUES.iter().any(|c| combined.contains(c));
    if !has_ui || HARD_CUES.iter().any(|c| combined.contains(c)) { return false; }
    let w_arr = spec["writes"].as_array();
    if w_arr.is_some_and(|a| a.len() > 4) { return false; }
    let bad_ext = |p: &str| [".rs", ".sql", ".py", ".go", ".c", ".cpp", ".sh", ".toml"].iter().any(|e| p.to_ascii_lowercase().ends_with(e));
    !w_arr.into_iter().flatten().filter_map(Value::as_str).any(bad_ext) && !combined.split_whitespace().any(|t| bad_ext(t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.')))
}

pub(super) fn classify_routing_tier_with_reason(spec: &Value, is_subagent: bool) -> (RoutingTier, &'static str) {
    if !is_subagent { return (RoutingTier::FullRigor, "top-level owner task -> full rigor"); }
    if spec["owner_override"] == true || spec["preserve_rigor"] == true || spec["full_rigor"] == true { return (RoutingTier::FullRigor, "explicit rigor override preserved"); }
    let mode = { let m = s(&spec["mode"]).trim().to_ascii_lowercase(); if m.is_empty() { s(&spec["subagent_mode"]).trim().to_ascii_lowercase() } else { m } };
    let is_ro_mode = matches!(mode.as_str(), "readonly" | "read_only" | "read-only");
    let (role, kind, combined) = spec_role_kind_text(spec);
    if is_device_control_intent(spec, &role, &kind, &combined) && !has_non_device_writes(&spec["writes"]) && !is_coding_or_rigor_intent(&role, &kind, &combined) { return (RoutingTier::FastDeviceControl, "interactive phone/GUI/browser control -> healthy fast tier"); }
    if is_bulk_scrape_intent(spec) { return (RoutingTier::FastBulkScrape, "bulk scraping/crawling/batch extraction -> healthy fast tier"); }
    if is_simple_ui_tweak_intent(spec, &combined) { return (RoutingTier::FastBoundedUiWrite, "simple bounded UI/CSS/copy tweak -> healthy fast tier"); }
    if !is_unset_runtime(&s(&spec["model"])) || !is_unset_runtime(&s(&spec["effort"])) { return (RoutingTier::FullRigor, "explicit model/effort override preserved"); }
    if mode == "write" || spec["read_only"] == false || spec["readonly"] == false || has_non_empty_writes(&spec["writes"]) { return (RoutingTier::FullRigor, "writable task -> full rigor"); }
    if HIGH_RIGOR_ROLES.contains(&role.as_str()) || HIGH_RIGOR_ROLES.contains(&kind.as_str()) || HIGH_RIGOR_PHRASES.iter().any(|p| combined.contains(p)) || combined.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| !t.is_empty() && HIGH_RIGOR_TOKENS.contains(&t)) { return (RoutingTier::FullRigor, "coding/architecture/verification/review intent -> full rigor"); }
    if is_ro_mode || spec["read_only"] == true || spec["readonly"] == true || FAST_SCAN_ROLES.contains(&role.as_str()) || FAST_SCAN_KINDS.contains(&kind.as_str()) { return (RoutingTier::FastReadOnlyScan, "strictly bounded read-only/research/triage scan"); }
    (RoutingTier::FullRigor, "default full rigor")
}

pub fn classify_routing_tier(spec: &Value, is_subagent: bool) -> RoutingTier {
    classify_routing_tier_with_reason(spec, is_subagent).0
}
