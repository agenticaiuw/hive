use std::io::Write;
use std::process::{Command, Stdio};

fn x_env() -> [(&'static str, &'static str); 2] {
    [("DISPLAY", ":99"), ("XAUTHORITY", "/home/ubuntu/.Xauthority-99")]
}

pub fn screen() -> Option<Vec<u8>> {
    Command::new("vm-shot").output().ok().filter(|o| o.status.success()).map(|o| o.stdout)
}

fn xdotool_type(secret: &str) -> Result<(), String> {
    let mut c = Command::new("xdotool")
        .args(["type", "--delay", "40", "--file", "-"])
        .envs(x_env())
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run xdotool: {e}"))?;
    c.stdin.take().unwrap().write_all(secret.as_bytes()).ok();
    c.wait().is_ok_and(|s| s.success()).then_some(()).ok_or_else(|| "xdotool failed".into())
}

pub fn type_password(site: &str, username: &str) -> Result<String, String> {
    let login = crate::cred::pick(site, username)?;
    xdotool_type(login["password"].as_str().ok_or(format!("No saved password for {site}"))?)?;
    Ok(format!(
        "Typed the password for {} ({}) into the focused field.",
        login["url"].as_str().unwrap_or(site),
        login["username"].as_str().unwrap_or("")
    ))
}

pub fn type_card_field(label: &str, field: &str) -> Result<String, String> {
    xdotool_type(&crate::cred::pick_card(label, field)?)?;
    Ok(format!("Typed saved card '{}' field '{field}'.", if label.is_empty() { "default" } else { label }))
}
