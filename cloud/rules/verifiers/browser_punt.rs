/// Extracts normalized lowercase web hosts (`www.` stripped) from URLs and bare web domains in `text`,
/// ignoring email addresses and source code filenames (e.g. `verifiers.rs`, `App.swift`, `utils.ts`).
pub fn extract_url_hosts(text: &str) -> Vec<String> {
    const WEB_TLDS: &[&str] = &[
        "com", "org", "net", "io", "ai", "dev", "app", "edu", "gov", "co", "uk", "de", "fr", "jp",
        "cn", "kr", "ca", "au", "me", "gg", "xyz", "cloud", "site", "tech", "info", "us", "tv",
        "so", "to", "pages", "workers", "run", "sh", "cc", "ly", "in", "eu", "nl", "ch", "se",
    ];
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`' | ',' | ';' | '!' | '?' | '*')) {
        let tok = raw.trim_matches(['.', ':', '-', '—', '–']);
        if tok.is_empty() { continue; }
        let low = tok.to_ascii_lowercase();
        let (has_scheme, cand) = if let Some(r) = low.strip_prefix("https://").or_else(|| low.strip_prefix("http://")) {
            (true, r)
        } else {
            if low.contains('@') { continue; }
            (false, low.as_str())
        };
        let auth = cand.split(['/', '?', '#']).next().unwrap_or("");
        let host = auth.rsplit('@').next().unwrap_or(auth).split(':').next().unwrap_or("").trim_end_matches('.');
        let host = host.strip_prefix("www.").unwrap_or(host);
        if !host.contains('.') || !host.bytes().any(|b| b.is_ascii_alphabetic()) { continue; }
        let labels: Vec<&str> = host.split('.').collect();
        let valid = labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        if !valid { continue; }
        let tld = *labels.last().unwrap_or(&"");
        if !has_scheme && !WEB_TLDS.contains(&tld) { continue; }
        let h = host.to_string();
        if !out.contains(&h) { out.push(h); }
    }
    out
}

/// Detects social SSO buttons (Google/GitHub/Apple/Microsoft/SSO) in `browser_read` output or element labels.
pub fn extract_sso_buttons_from_elements(elements_text: &str) -> Vec<String> {
    const PROVIDERS: &[&str] = &["google", "github", "apple", "microsoft"];
    const AUTH_CUES: &[&str] = &["sign in", "signin", "log in", "login", "continue with", "register", "sign up", "signup", "connect with", "authenticate", "oauth", "sso", "with google", "with github", "with apple", "with microsoft"];
    let mut out = Vec::new();
    for raw in elements_text.lines() {
        let t = raw.trim();
        if t.is_empty() { continue; }
        let label = if let Some(rest) = t.strip_prefix('[') {
            let Some((_, after)) = rest.split_once(']') else { continue };
            let after = after.trim();
            let role = after.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            if matches!(role.as_str(), "heading" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p") { continue; }
            if let (Some(q1), Some(q2)) = (after.find('"'), after.rfind('"')) { if q2 > q1 { after[q1 + 1..q2].trim() } else { after } } else { after }
        } else { t };
        if label.is_empty() || label.len() > 80 { continue; }
        let norm: String = label.to_ascii_lowercase().chars().map(|c| if matches!(c, '/' | '-' | '_') { ' ' } else { c }).collect();
        let has_prov = PROVIDERS.iter().any(|p| norm.contains(p));
        let has_auth = AUTH_CUES.iter().any(|a| norm.contains(a));
        let is_sso = (has_prov && has_auth) || (norm.contains("sso") && ["sign in", "signin", "log in", "login", "continue", "single sign"].iter().any(|a| norm.contains(a)));
        if is_sso && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(label)) { out.push(label.to_string()); }
    }
    out
}

/// Returns true when a pause reason, owner need, or owner task punts web-dashboard/browser actions
/// back to the owner without citing a genuine human-only blocker. When `untried_sso_available` is true,
/// email/password CAPTCHA or missing vault credentials do NOT excuse punting before trying social SSO.
pub fn check_manual_browser_punt_with_sso(text: &str, untried_sso_available: bool) -> bool {
    let low = text.to_ascii_lowercase();
    if low.trim().is_empty() { return false; }
    const HARD_HUMAN: &[&str] = &[
        "2fa", "two-factor", "mfa", "totp", "passkey", "touch id", "face id", "biometric",
        "authenticator", "sms code", "one-time code", "verification code", "security key",
        "kyc", "ssn", "social security", "ein", "tax id", "bank account", "routing number",
        "identity verification", "passport", "driver's license", "drivers license",
        "approve purchase", "confirm payment", "billing approval", "credit card",
        "safari extension returned", "extension offline", "extension disconnected", "browser_open failed",
    ];
    if HARD_HUMAN.iter().any(|k| low.contains(k)) { return false; }
    const SOFT_GATE: &[&str] = &[
        "captcha", "recaptcha", "hcaptcha", "turnstile", "verify you are human",
        "not in vault", "no saved login", "vault has no", "login failed", "after trying", "attempted browser_open",
    ];
    if !untried_sso_available && SOFT_GATE.iter().any(|k| low.contains(k)) { return false; }
    let hosts = extract_url_hosts(text);
    let has_portal_host = hosts.iter().any(|h| h.starts_with("dashboard.") || h.starts_with("dash.") || h.starts_with("console.") || h.contains("appstoreconnect"));
    if has_portal_host || low.contains("/settings/payment_methods") {
        return true;
    }
    let is_deploy_review_pause = !untried_sso_available
        && ["deploy", "production", "promote", "ship to prod", "go live", "release", "staging", "preview"].iter().any(|k| low.contains(k))
        && ["approv", "confirm", "ready to", "sign off", "sign-off", "go ahead", "proceed"].iter().any(|k| low.contains(k))
        && !["sign in", "sign into", "signin", "log in", "log into", "login", "register", "create account", "dashboard", "admin console", "cloud console", "developer portal", "app store connect", "play console"].iter().any(|k| low.contains(k));
    if is_deploy_review_pause { return false; }
    const SURFACES: &[&str] = &[
        "in safari", "safari tab", "open safari", "in chrome", "chrome tab", "in your browser", "browser tab",
        "dashboard", "admin console", "cloud console", "developer portal", "web portal", "payment methods",
        "app store connect", "play console", "stripe settings", "cloudflare settings", "account settings",
    ];
    const ACTIONS: &[&str] = &[
        "toggle ", "enable ", "turn on ", "turn off ", "click ", "open ", "opened ", "go to ",
        "navigate to ", "visit ", "sign in", "sign into", "signin", "log in", "log into", "login",
        "register", "create account", "create an account", "paste ", "copy ", "add the key", "add key",
        "set up ", "configure ", "flip ", "do not have your", "don't have your", "no access to your",
        "cannot access your", "can't access your", "manually ", "requires owner", "submit the form",
    ];
    (!hosts.is_empty() || SURFACES.iter().any(|t| low.contains(t))) && ACTIONS.iter().any(|a| low.contains(a))
}

/// Returns true when a pause reason, owner need, or owner task punts web-dashboard/browser actions
/// back to the owner without citing a genuine human-only blocker (CAPTCHA, 2FA/Passkey, KYC/bank/SSN,
/// or a prior failed browser/vault attempt).
pub fn check_manual_browser_punt(text: &str) -> bool { check_manual_browser_punt_with_sso(text, false) }
