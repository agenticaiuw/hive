//! Cloud VM workspace mirroring and request context patching for session transfers.

use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn patch_requests(hive: &Hive, aid: i64, tid: i64, agent_col: &str, patch: &[(&str, Value)]) {
    for r in hive.db.all("select distinct request_id from tasks where (agent_id=? or id=?) and request_id>0", args!(aid, tid)) {
        let rid = r["request_id"].as_i64().unwrap_or(0);
        let Some(row) = (rid > 0).then(|| hive.db.get("select context from requests where id=?", args!(rid))).flatten() else { continue };
        let mut ctx: Value = serde_json::from_str(&s(&row["context"])).unwrap_or_else(|_| json!({}));
        if !ctx.is_object() { ctx = json!({}); }
        if let Some(m) = ctx.as_object_mut() {
            for (k, v) in patch { m.insert((*k).to_string(), v.clone()); }
        }
        hive.db.run("update requests set agent=?, context=? where id=?", args!(agent_col, ctx.to_string(), rid));
    }
}

fn check_vm_cli_warnings(vm_dir: &std::path::Path, remote: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let has_wrangler = vm_dir.join("wrangler.toml").exists()
        || vm_dir.join("wrangler.jsonc").exists()
        || vm_dir.join("wrangler.json").exists();
    if has_wrangler {
        let ok = std::process::Command::new("wrangler").args(["whoami"]).output().is_ok_and(|o| o.status.success())
            || std::env::var("CLOUDFLARE_API_TOKEN").is_ok_and(|v| !v.trim().is_empty());
        if !ok {
            warnings.push("Cloud VM `wrangler` login is not configured yet (Cloudflare deploys will need `wrangler login` or `CLOUDFLARE_API_TOKEN`).".into());
        }
    }
    if remote.contains("github.com") {
        let ok = std::process::Command::new("gh").args(["auth", "status"]).output().is_ok_and(|o| o.status.success());
        if !ok {
            warnings.push("Cloud VM `gh` CLI is not logged in yet (GitHub operations may need `gh auth login` or SSH deploy key).".into());
        }
    }
    warnings
}

fn pack_mac_workspace_via_node(hive: &Arc<Hive>, mac_node: &Value, aid: i64, folder: &str) -> Result<Value, String> {
    let folder_json = serde_json::to_string(folder).map_err(|e| e.to_string())?;
    let py = format!(r#"python3 - <<'HIVE_SYNC_PY'
import base64, json, os, subprocess, sys, tempfile
root = {folder_json}
if not os.path.isdir(root):
    print(json.dumps({{"error": f"Folder not found on Mac: {{root}}"}})); sys.exit(0)
def git(*args, binary=False):
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0")
    p = subprocess.run(["git", "-C", root, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    if p.returncode != 0: return None
    return p.stdout if binary else p.stdout.decode("utf-8", "replace").strip()
def safe_rel(rel):
    r = rel.strip()
    if not r or r.startswith("/") or r.startswith("\\") or "\\" in r or ":" in r or "\x00" in r: return False
    for seg in r.lower().split("/"):
        if seg in ("", ".", "..", ".git", ".hive", ".env") or seg.startswith((".env.", "id_rsa", "id_ed25519")) or seg.endswith((".pem", ".key", ".p12")) or "secret" in seg or "credential" in seg:
            return False
    return True
is_git = (git("rev-parse", "--is-inside-work-tree") == "true")
remote = git("remote", "get-url", "origin") or "" if is_git else ""
branch = git("rev-parse", "--abbrev-ref", "HEAD") or "" if is_git else ""
commit = git("rev-parse", "HEAD") or "" if is_git else ""
bundle_b64, unpushed_commits, unpushed_too_large = "", 0, False
if is_git and commit:
    on_remote = bool((git("branch", "-r", "--contains", "HEAD") or "").strip())
    if not on_remote:
        has_rem = bool((git("for-each-ref", "--count=1", "refs/remotes") or "").strip())
        cnt_s = git("rev-list", "--count", "HEAD", "--not", "--remotes") if has_rem else git("rev-list", "--count", "HEAD")
        try: unpushed_commits = int(cnt_s or "1")
        except Exception: unpushed_commits = 1
        fd, bp = tempfile.mkstemp(prefix="hive-pack-", suffix=".bundle"); os.close(fd)
        try:
            ok = False
            if has_rem:
                ok = subprocess.run(["git", "-C", root, "bundle", "create", bp, "HEAD", "--not", "--remotes"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
            if not ok:
                ok = subprocess.run(["git", "-C", root, "bundle", "create", bp, "HEAD"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
            if ok and os.path.isfile(bp):
                raw = open(bp, "rb").read()
                if len(raw) <= 4 * 1024 * 1024: bundle_b64 = base64.b64encode(raw).decode("ascii")
                else: unpushed_too_large = True
        finally:
            try: os.unlink(bp)
            except OSError: pass
patch = ""
if is_git:
    diff_b = git("diff", "HEAD", "--binary", binary=True) or b""
    if len(diff_b) <= 2 * 1024 * 1024: patch = diff_b.decode("utf-8", "replace")
files, total = [], 0
SKIP_DIRS = {{".git", ".hive", "node_modules", "target", ".venv", "venv", "dist", "build", ".next", "__pycache__", ".cache"}}
def add_file(rel):
    global total
    if len(files) >= 200 or total >= 2 * 1024 * 1024 or not safe_rel(rel): return
    p = os.path.join(root, rel)
    if not os.path.isfile(p) or os.path.islink(p): return
    sz = os.path.getsize(p)
    if sz > 256 * 1024 or total + sz > 2 * 1024 * 1024: return
    data = open(p, "rb").read()
    total += len(data)
    files.append({{"path": rel, "b64": base64.b64encode(data).decode("ascii")}})
if is_git:
    for rel in (git("ls-files", "--others", "--exclude-standard") or "").splitlines():
        add_file(rel)
else:
    for dp, dns, fns in os.walk(root):
        dns[:] = [d for d in sorted(dns) if d.lower() not in SKIP_DIRS]
        for fn in sorted(fns):
            add_file(os.path.relpath(os.path.join(dp, fn), root).replace("\\", "/"))
print("__HIVE_SYNC_JSON__" + json.dumps({{"is_git": is_git, "remote": remote, "branch": branch, "commit": commit, "bundle_b64": bundle_b64, "unpushed_commits": unpushed_commits, "unpushed_too_large": unpushed_too_large, "patch": patch, "files": files}}))
HIVE_SYNC_PY"#);
    let res = hive.call_node(mac_node, "mac_shell", &json!({"command": py, "timeout": 60}), aid, 65)?;
    let txt = s(&res["text"]);
    let payload = txt.rsplit("__HIVE_SYNC_JSON__").next().unwrap_or(txt.trim()).trim();
    let v: Value = serde_json::from_str(payload).map_err(|_| format!("Mac sync returned unexpected output: {}", short(txt.trim(), 200)))?;
    if !s(&v["error"]).is_empty() { return Err(s(&v["error"])); }
    Ok(v)
}

/// Mirror a local Mac/device workspace onto the Cloud VM when transferring/handing off a session to Cloud,
/// rebind `projects.path` & `requests.context.folder` (preserving `local_folder` for switching back), and report honest warnings.
pub(crate) fn sync_workspace_to_cloud_vm(hive: &Arc<Hive>, aid: i64, tid: i64, proj_raw: &str, folder_raw: &str) -> Value {
    let folder = crate::db::canonical_folder(folder_raw);
    let mut slug = crate::hive::project_lead::canonical_project_slug(hive, proj_raw);
    if slug.is_empty() && !folder.is_empty() { slug = hive_protocol::infer_project(&folder); }
    if slug.is_empty() || folder.is_empty() {
        return json!({"status": "skipped", "reason": "no_workspace", "warnings": []});
    }
    let ts = now();
    let vm_dir = if slug.eq_ignore_ascii_case("hive") {
        hive.repo.clone().or_else(|| hive.project_dir(&slug).ok()).unwrap_or_else(|| std::path::PathBuf::from(&folder))
    } else if std::path::Path::new(&folder).is_dir() {
        std::path::PathBuf::from(&folder)
    } else {
        match hive.project_dir(&slug) {
            Ok(d) => d,
            Err(e) => return json!({"status": "error", "error": e, "warnings": [e]}),
        }
    };
    let vm_path = vm_dir.to_string_lossy().into_owned();
    let rebind = |local_src: &str| {
        hive.db.run("update projects set path=?, node='vm', default_nodes='[\"vm\"]', updated=? where lower(slug)=lower(?)", args!(vm_path.clone(), ts, slug.clone()));
        let mut p = vec![("folder", json!(vm_path.clone())), ("project", json!(slug.clone()))];
        if !local_src.is_empty() && local_src != vm_path { p.push(("local_folder", json!(local_src))); }
        patch_requests(hive, aid, tid, "", &p);
    };
    if std::path::Path::new(&folder).is_dir() || (slug.eq_ignore_ascii_case("hive") && vm_dir.is_dir()) {
        rebind(if folder != vm_path { &folder } else { "" });
        let warnings = if hive.is_stub() { vec![] } else { check_vm_cli_warnings(&vm_dir, "") };
        return json!({"status": "already_on_vm", "vm_path": vm_path, "local_folder": if folder != vm_path { folder } else { String::new() }, "warnings": warnings});
    }
    let mac_node = (!hive.is_stub()).then(|| {
        hive.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 3", &[])
            .into_iter().find(crate::hive::node_online)
    }).flatten();
    if let Some(node) = mac_node {
        match pack_mac_workspace_via_node(hive, &node, aid, &folder).and_then(|snap| hive_protocol::sync::apply(&vm_dir, &snap).map(|r| (snap, r))) {
            Ok((snap, applied)) => {
                rebind(&folder);
                let mut warnings = check_vm_cli_warnings(&vm_dir, &s(&snap["remote"]));
                if snap["unpushed_too_large"] == true {
                    warnings.push(format!("Unpushed local commits on `{}` exceeded the 4 MB bundle limit — push the branch from your Mac so Cloud VM gets full history.", s(&snap["branch"])));
                } else if applied["commit_synced"] == false {
                    warnings.push(format!("Could not verify exact commit {} on Cloud VM (checked out `{}`).", short(&s(&snap["commit"]), 10), s(&snap["branch"])));
                }
                let unpushed = applied["unpushed_commits"].as_u64().unwrap_or(0);
                let note = format!("Mirrored `{folder}` → `{vm_path}` on Cloud VM (branch `{}`{}{}).", s(&snap["branch"]), if unpushed > 0 { format!(", {unpushed} unpushed commit(s)") } else { String::new() }, if warnings.is_empty() { String::new() } else { format!(" Warning: {}", warnings.join(" ")) });
                hive.log(aid, tid, 0, "hive", &note);
                return json!({"status": "synced", "vm_path": vm_path, "local_folder": folder, "branch": s(&snap["branch"]), "commit": s(&snap["commit"]), "commit_synced": applied["commit_synced"], "unpushed_commits": unpushed, "files_synced": applied["files_synced"], "warnings": warnings});
            }
            Err(err) => {
                let mut warnings = vec![format!("Could not mirror `{folder}` from Mac ({err}).")];
                if vm_dir.is_dir() {
                    rebind(&folder);
                    warnings.push(format!("Using existing Cloud VM checkout at `{vm_path}` (latest Mac edits not synced)."));
                    hive.log(aid, tid, 0, "hive", &warnings.join(" "));
                    return json!({"status": "using_existing_vm_copy", "vm_path": vm_path, "local_folder": folder, "warnings": warnings});
                }
                hive.log(aid, tid, 0, "hive", &warnings[0]);
                return json!({"status": "sync_failed", "local_folder": folder, "error": err, "warnings": warnings});
            }
        }
    }
    if vm_dir.is_dir() {
        rebind(&folder);
        let warn = format!("Your Mac is offline, so Cloud VM is using the existing checkout at `{vm_path}` (newer local Mac edits were not copied yet).");
        hive.log(aid, tid, 0, "hive", &warn);
        return json!({"status": "using_existing_vm_copy", "vm_path": vm_path, "local_folder": folder, "warnings": [warn]});
    }
    let warn = format!("Your Mac is offline, so local files at `{folder}` could not be copied to the Cloud VM yet. Bring your Mac online and click Hand off to Cloud VM again to mirror the repo.");
    hive.log(aid, tid, 0, "hive", &warn);
    json!({"status": "mac_offline", "local_folder": folder, "warnings": [warn]})
}
