//! Encrypted credential vault (`systemd-creds` on Linux, macOS Keychain on macOS).
//! Secrets never enter LLM context or safe-listing APIs.
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};

#[cfg(not(target_os = "macos"))]
const DIR: &str = "/var/lib/hive-credentials";
#[cfg(not(target_os = "macos"))]
const NAME: &str = "hive-logins";
const PSL2: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "co.jp", "ne.jp", "or.jp", "com.au", "net.au", "org.au",
    "com.cn", "com.br", "co.in", "co.nz", "com.tw", "com.hk", "com.sg", "co.kr", "com.mx", "com.za", "co.za",
];

#[cfg(not(target_os = "macos"))]
fn store() -> String { format!("{DIR}/store.cred") }
fn s(v: &Value) -> &str { v.as_str().unwrap_or("").trim() }
fn is_card(v: &Value) -> bool { s(&v["kind"]) == "card" }
fn host(url: &str) -> String { crate::memory::normalize_host(url) }

/// Match exact normalized host, or a subdomain of a saved 2-label apex site (never a public suffix or sub-subdomain).
pub fn host_matches(req_url: &str, saved_url: &str) -> bool {
    let (req, saved) = (host(req_url), host(saved_url));
    if req.is_empty() || saved.is_empty() { return false; }
    req == saved || (saved.matches('.').count() == 1 && !PSL2.contains(&saved.as_str()) && req.ends_with(&format!(".{saved}")))
}

#[cfg(target_os = "macos")]
fn load() -> Result<Vec<Value>, String> {
    let o = Command::new("/usr/bin/security").args(["find-generic-password", "-s", "app.hive.credentials", "-a", "vault", "-w"]).output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Ok(vec![]); }
    let hex = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if hex.is_empty() { return Ok(vec![]); }
    let mut raw = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let chunk = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        raw.push(u8::from_str_radix(chunk, 16).map_err(|e| e.to_string())?);
    }
    serde_json::from_slice(&raw).map_err(|e| e.to_string())
}

#[cfg(not(target_os = "macos"))]
fn load() -> Result<Vec<Value>, String> {
    if !std::path::Path::new(&store()).exists() { return Ok(vec![]); }
    let o = Command::new("systemd-creds").args(["decrypt", &format!("--name={NAME}"), &store(), "-"]).output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(format!("couldn't open credentials: {}", String::from_utf8_lossy(&o.stderr).trim())); }
    serde_json::from_slice(&o.stdout).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn save(entries: &[Value]) -> Result<(), String> {
    use std::fmt::Write as _;
    let raw = serde_json::to_vec(entries).map_err(|e| e.to_string())?;
    let mut hex = String::with_capacity(raw.len() * 2);
    for byte in raw { let _ = write!(&mut hex, "{byte:02x}"); }
    let mut c = Command::new("/usr/bin/security").arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = c.stdin.take() {
        writeln!(stdin, "add-generic-password -U -s app.hive.credentials -a vault -w {hex}").map_err(|e| e.to_string())?;
    }
    let o = c.wait_with_output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(format!("macOS Keychain save failed: {}", String::from_utf8_lossy(&o.stderr).trim())); }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn save(entries: &[Value]) -> Result<(), String> {
    std::fs::create_dir_all(DIR).and_then(|_| private(DIR, 0o700)).map_err(|e| e.to_string())?;
    let part = format!("{}.part", store());
    let mut c = Command::new("systemd-creds").args(["encrypt", &format!("--name={NAME}"), "-", &part]).stdin(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    c.stdin.take().unwrap().write_all(serde_json::to_string(entries).unwrap().as_bytes()).map_err(|e| e.to_string())?;
    if !c.wait().is_ok_and(|st| st.success()) { return Err("systemd-creds couldn't encrypt".into()); }
    std::fs::rename(&part, store()).and_then(|_| private(&store(), 0o600)).map_err(|e| e.to_string())
}

fn safe_entry(v: &Value) -> Value {
    if is_card(v) { json!({"kind":"card","label":s(&v["label"]),"brand":s(&v["brand"]),"last4":s(&v["last4"])}) }
    else { json!({"kind":"login","site":host(s(&v["url"])),"url":s(&v["url"]),"username":s(&v["username"])}) }
}

pub fn list_safe() -> Result<Vec<Value>, String> { Ok(load()?.iter().map(safe_entry).collect()) }

pub fn matching_logins(url: &str) -> Vec<(String, String)> {
    let Ok(entries) = load() else { return vec![]; };
    entries.iter()
        .filter(|l| !is_card(l) && (host_matches(url, s(&l["url"])) || host_matches(s(&l["url"]), url)))
        .map(|l| (host(s(&l["url"])), s(&l["username"]).to_string()))
        .collect()
}

pub fn add_login(site: &str, username: &str, password: &str) -> Result<Value, String> {
    let h = host(site);
    if h.is_empty() { return Err("Give a valid website domain (e.g. github.com).".into()); }
    if password.is_empty() { return Err("Give a password to save.".into()); }
    let user = username.trim();
    let mut e: Vec<Value> = load()?.into_iter().filter(|l| !(!is_card(l) && host(s(&l["url"])) == h && s(&l["username"]) == user)).collect();
    let entry = json!({"kind":"login","title":h,"url":site.trim(),"username":user,"password":password});
    let out = safe_entry(&entry);
    e.push(entry);
    save(&e)?;
    Ok(out)
}

pub fn remove_login(site: &str, username: &str) -> Result<usize, String> {
    let h = host(site);
    if h.is_empty() { return Err("Give the site to remove.".into()); }
    let user = username.trim();
    let e = load()?;
    let k: Vec<Value> = e.iter().filter(|l| !(!is_card(l) && host(s(&l["url"])) == h && (user.is_empty() || s(&l["username"]) == user))).cloned().collect();
    let removed = e.len() - k.len();
    if removed > 0 { save(&k)?; }
    Ok(removed)
}

pub fn pick(site: &str, username: &str) -> Result<Value, String> { select(&load()?, site, username) }
pub fn pick_card(label: &str, field: &str) -> Result<String, String> { select_card(&load()?, label, field) }

fn select(entries: &[Value], site: &str, username: &str) -> Result<Value, String> {
    let h = host(site);
    if h.is_empty() { return Err("Give the login's site.".into()); }
    let exact: Vec<&Value> = entries.iter().filter(|l| !is_card(l) && host(s(&l["url"])) == h && (username.is_empty() || s(&l["username"]) == username)).collect();
    let found = if !exact.is_empty() { exact } else { entries.iter().filter(|l| !is_card(l) && host_matches(site, s(&l["url"])) && (username.is_empty() || s(&l["username"]) == username)).collect() };
    match found.len() { 1 => Ok(found[0].clone()), 0 => Err(format!("No saved login for {site}")), _ => Err(format!("{site} has several logins; give username.")) }
}
fn select_card(entries: &[Value], label: &str, field: &str) -> Result<String, String> {
    let (field, label) = (field.trim().to_ascii_lowercase(), label.trim());
    if !matches!(field.as_str(), "number" | "exp" | "cvv" | "zip" | "cardholder") { return Err("Card field must be: number, exp, cvv, zip, cardholder.".into()); }
    let cards: Vec<&Value> = entries.iter().filter(|e| is_card(e) && (label.is_empty() || s(&e["label"]).eq_ignore_ascii_case(label))).collect();
    let card = match cards.len() { 1 => cards[0], 0 => return Err(format!("No saved payment card '{}'", if label.is_empty() { "(any)" } else { label })), _ => return Err("Several saved cards; give label.".into()) };
    let val = s(&card[&field]);
    if val.is_empty() { Err(format!("Saved card has no {field}.")) } else { Ok(val.into()) }
}

fn prompt_secret(prompt: &str) -> String {
    eprint!("{prompt}");
    let echo = |on: &str| { Command::new("stty").arg(on).stdin(Stdio::inherit()).stderr(Stdio::null()).status().ok(); };
    echo("-echo");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok();
    echo("echo");
    eprintln!();
    line.trim_end_matches(['\r', '\n']).trim().into()
}

pub fn main(args: &[String]) -> Result<(), String> {
    let arg = |i: usize| args.get(i).map(|a| a.trim()).unwrap_or("");
    match arg(0) {
        "list" => for e in list_safe()? {
            if e["kind"] == "card" { println!("card:{}\t{} ****{}", s(&e["label"]), s(&e["brand"]), s(&e["last4"])); }
            else { println!("{}\t{}", s(&e["site"]), s(&e["username"])); }
        },
        "add" if !arg(1).is_empty() => {
            let pw = prompt_secret(&format!("Password for {} at {}: ", arg(2), host(arg(1))));
            let out = add_login(arg(1), arg(2), &pw)?;
            println!("Saved login for {}.", s(&out["site"]));
        }
        "add-card" if !arg(1).is_empty() => {
            let (label, brand) = (arg(1), if arg(2).is_empty() { "card" } else { arg(2) });
            let num: String = prompt_secret(&format!("Card number for {label}: ")).chars().filter(|c| c.is_ascii_digit()).collect();
            if num.len() < 12 { return Err("card number too short".into()); }
            let last4 = num[num.len() - 4..].to_string();
            let (exp, cvv, zip, holder) = (prompt_secret("Expiry (MM/YY): "), prompt_secret("CVV: "), prompt_secret("Billing ZIP: "), prompt_secret("Cardholder: "));
            let mut e: Vec<Value> = load()?.into_iter().filter(|e| !(is_card(e) && s(&e["label"]).eq_ignore_ascii_case(label))).collect();
            e.push(json!({"kind":"card","label":label,"brand":brand,"last4":last4,"number":num,"exp":exp,"cvv":cvv,"zip":zip,"cardholder":holder}));
            save(&e)?;
            println!("Saved card '{label}' ({brand} ****{last4}).");
        }
        "remove" if !arg(1).is_empty() => println!("Removed {} login(s).", remove_login(arg(1), arg(2))?),
        "remove-card" if !arg(1).is_empty() => {
            let e = load()?;
            let k: Vec<Value> = e.iter().filter(|x| !(is_card(x) && s(&x["label"]).eq_ignore_ascii_case(arg(1)))).cloned().collect();
            save(&k)?;
            println!("Removed {} card(s).", e.len() - k.len());
        }
        _ => return Err("usage: hive-cred list | add <site> [user] | remove <site> [user] | add-card <label> [brand] | remove-card <label>".into()),
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn private(path: &str, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn private(_: &str, _: u32) -> std::io::Result<()> { Ok(()) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_exact_and_safe_apex_subdomains_without_leaking_secrets() {
        let logins = vec![
            json!({"url":"login.example.com","username":"a","password":"test"}),
            json!({"url":"login.example.com","username":"b","password":"test2"}),
            json!({"url":"google.com","username":"alice@example.com","password":"gpw"}),
            json!({"url":"co.uk","username":"bad","password":"nope"}),
            json!({"kind":"card","label":"personal","brand":"visa","last4":"4242","number":"4242424242424242","exp":"12/29","cvv":"123","zip":"53703","cardholder":"Owner"}),
        ];
        assert!(select(&logins, "example.com", "a").is_err());
        assert!(select(&logins, "evil.login.example.com", "a").is_err());
        assert!(select(&logins, "login.example.com", "").is_err());
        assert_eq!(select(&logins, "https://login.example.com/", "b").unwrap()["password"], "test2");
        assert_eq!(select(&logins, "https://accounts.google.com/signin", "").unwrap()["password"], "gpw");
        assert_eq!(select(&logins, "https://www.google.com", "").unwrap()["password"], "gpw");
        assert!(select(&logins, "https://evilgoogle.com", "").is_err());
        assert!(select(&logins, "https://bank.co.uk", "").is_err());
        assert_eq!(select_card(&logins, "personal", "exp").unwrap(), "12/29");
        assert!(select_card(&logins, "personal", "unknown").is_err());
        for raw in &logins {
            let safe = safe_entry(raw);
            assert!(safe.get("password").is_none() && safe.get("number").is_none() && safe.get("cvv").is_none());
        }
    }
}

#[allow(unexpected_cfgs)]
mod kani_proofs {
    #[cfg(kani)]
    #[kani::proof]
    fn prove_host_matches_blocks_spoofs_and_public_suffixes() {
        let psl_idx: usize = kani::any();
        kani::assume(psl_idx < super::PSL2.len());
        let suffix = super::PSL2[psl_idx];
        assert!(!super::host_matches("", suffix) && !super::host_matches(suffix, ""));
        assert!(!super::host_matches(&format!("bank.{suffix}"), suffix));
        assert!(!super::host_matches("evilgoogle.com", "google.com"));
        assert!(!super::host_matches("evil.login.example.com", "login.example.com"));
        assert!(super::host_matches("accounts.google.com", "google.com") && super::host_matches("login.example.com", "login.example.com"));
    }
}
