//! T3-Code-style developer workspace backend: git status/diff/branches/commit/push/revert/PR,
//! file listing/reading, and integrated terminal commands on either the server or any connected Mac/Windows node.
use crate::args;
use crate::hive::Hive;
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::path::{Component, Path};
use std::process::Command;
use std::sync::Arc;

fn sh_quote(x: &str) -> String { format!("'{}'", x.replace('\'', "'\\''")) }

fn safe_rel(p: &str) -> Result<&str, String> {
    let p = p.trim();
    if p.is_empty() || p.starts_with('/') || p.contains('\0') || Path::new(p).components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Invalid relative file path.".into());
    }
    Ok(p)
}

fn run_cmd(hive: &Arc<Hive>, node_id: &str, cwd: &str, cmd: &str, secs: u64) -> Result<String, String> {
    let full = format!("cd {} && {}", sh_quote(cwd), cmd);
    if node_id.is_empty() || node_id == "server" || node_id == "vm" {
        let out = Command::new("/bin/sh").args(["-lc", &full]).output().map_err(|e| e.to_string())?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        return if out.status.success() { Ok(text) } else { Err(if text.trim().is_empty() { format!("exit {}", out.status) } else { text }) };
    }
    let node = hive.db.get("select * from nodes where id=?", args!(node_id))
        .or_else(|| hive.db.get("select * from nodes where kind=? order by seen desc limit 1", args!(node_id)))
        .ok_or_else(|| format!("Device {node_id} not found."))?;
    let kind = s(&node["kind"]);
    let tool = match kind.as_str() { "mac" => "mac_shell", "windows" => "windows_shell", _ => return Err(format!("{kind} has no shell.")) };
    let v = hive.call_node(&node, tool, &json!({ "command": full }), 0, secs)?;
    Ok(v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
}

pub fn parse_status(raw: &str) -> Value {
    let mut branch = String::new();
    let mut changes = Vec::new();
    for line in raw.lines() {
        if let Some(b) = line.strip_prefix("## ") {
            branch = b.split("...").next().unwrap_or(b).trim().to_string();
        } else if line.len() >= 4 {
            changes.push(json!({ "code": line[..2].trim(), "path": line[3..].trim() }));
        }
    }
    json!({ "branch": branch, "changes": changes })
}

pub fn handle(hive: &Arc<Hive>, b: &Value) -> Result<Value, String> {
    let action = s(&b["action"]);
    let slug = s(&b["project"]);
    let proj = if !slug.is_empty() { hive.db.get("select * from projects where slug=?", args!(slug)) } else { None };
    let cwd = {
        let p = s(&b["path"]);
        if !p.trim().is_empty() { p.trim().to_string() }
        else if let Some(ref r) = proj {
            let rp = s(&r["path"]);
            if !rp.trim().is_empty() { rp } else { hive.repo.as_ref().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| ".".into()) }
        } else { hive.repo.as_ref().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| ".".into()) }
    };
    let node = {
        let n = s(&b["node"]);
        if !n.trim().is_empty() { n } else { proj.as_ref().map(|r| s(&r["node"])).unwrap_or_default() }
    };

    match action.as_str() {
        "status" => {
            let raw = run_cmd(hive, &node, &cwd, "git status --porcelain=v1 -b 2>&1 || true", 20)?;
            let mut v = parse_status(&raw);
            let branches = run_cmd(hive, &node, &cwd, "git branch --format='%(refname:short)' 2>/dev/null || true", 15).unwrap_or_default();
            v["branches"] = json!(branches.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>());
            v["cwd"] = json!(cwd);
            v["node"] = json!(node);
            Ok(v)
        }
        "diff" => {
            let file = s(&b["file"]);
            let cmd = if file.trim().is_empty() {
                "git diff --no-color --stat && echo '---DIFF---' && git diff --no-color | head -c 120000".into()
            } else {
                let rel = sh_quote(safe_rel(&file)?);
                format!("d=$(git diff --no-color HEAD -- {rel} 2>/dev/null); if [ -n \"$d\" ]; then printf '%s' \"$d\"; else sed -n '1,300p' {rel} 2>/dev/null | sed 's/^/+ /'; fi | head -c 120000")
            };
            let diff = run_cmd(hive, &node, &cwd, &cmd, 25)?;
            Ok(json!({ "diff": diff, "file": file, "cwd": cwd }))
        }
        "files" => {
            let raw = run_cmd(hive, &node, &cwd, "(git ls-files --cached --others --exclude-standard 2>/dev/null || find . -maxdepth 3 -not -path '*/.*' -not -path './target/*' -not -path './node_modules/*' | sed 's|^./||') | head -n 600", 20)?;
            let files: Vec<&str> = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            Ok(json!({ "files": files, "cwd": cwd }))
        }
        "read" => {
            let f = s(&b["file"]);
            let rel = safe_rel(&f)?;
            let content = run_cmd(hive, &node, &cwd, &format!("head -c 100000 {}", sh_quote(rel)), 15)?;
            Ok(json!({ "file": rel, "content": content }))
        }
        "git" => {
            let op = s(&b["op"]);
            let cmd = match op.as_str() {
                "commit" => {
                    let msg = s(&b["message"]);
                    if msg.trim().is_empty() { return Err("Enter a commit message.".into()); }
                    format!("git add -A && git commit -m {}", sh_quote(msg.trim()))
                }
                "push" => "git push".into(),
                "pull" => "git pull --rebase".into(),
                "checkout" => {
                    let br = s(&b["branch"]);
                    if br.trim().is_empty() { return Err("Give a branch name.".into()); }
                    let q = sh_quote(br.trim());
                    if b["create"].as_bool().unwrap_or(false) { format!("git checkout -b {q}") } else { format!("git checkout {q}") }
                }
                "revert" => {
                    let f = s(&b["file"]);
                    let rel = safe_rel(&f)?;
                    format!("git checkout -- {} 2>/dev/null || rm -f {}", sh_quote(rel), sh_quote(rel))
                }
                "pr" => {
                    let title = s(&b["title"]);
                    if title.trim().is_empty() { "gh pr create --draft --fill".into() }
                    else { format!("gh pr create --draft --title {} --body ''", sh_quote(title.trim())) }
                }
                _ => return Err(format!("Unknown git op '{op}'.")),
            };
            let output = run_cmd(hive, &node, &cwd, &cmd, 60)?;
            Ok(json!({ "ok": true, "op": op, "output": output }))
        }
        "exec" => {
            let cmd = s(&b["command"]);
            if cmd.trim().is_empty() { return Err("Enter a command.".into()); }
            match run_cmd(hive, &node, &cwd, cmd.trim(), 90) {
                Ok(output) => Ok(json!({ "ok": true, "output": output, "cwd": cwd })),
                Err(output) => Ok(json!({ "ok": false, "output": output, "cwd": cwd })),
            }
        }
        _ => Err(format!("Unknown workspace action '{action}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_porcelain_status_and_blocks_traversal() {
        let st = parse_status("## main...origin/main [ahead 1]\n M cloud/server/src/api.rs\n?? new.txt\n");
        assert_eq!(st["branch"], "main");
        assert_eq!(st["changes"].as_array().unwrap().len(), 2);
        assert_eq!(st["changes"][0]["path"], "cloud/server/src/api.rs");
        assert!(safe_rel("../etc/passwd").is_err());
        assert!(safe_rel("/etc/passwd").is_err());
        assert_eq!(safe_rel("cloud/server/src/api.rs").unwrap(), "cloud/server/src/api.rs");
    }
}
