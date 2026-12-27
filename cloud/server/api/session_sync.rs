//! Single-coordinator lease state machine (seamless continuation safe), `/api/inbox`, and two-way session transfer.

use crate::{args, db::now, hive::{CoordinatorMeta, Hive}, http::{Req, Res}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

const LEASE_TTL_MS: i64 = 180_000;

pub(crate) fn clear_lease_hard(hive: &Hive, aid: i64) {
    if aid > 0 {
        hive.external_active.lock().unwrap().remove(&aid);
        hive.coordinator_leases.lock().unwrap().remove(&aid);
        hive.coordinator_meta.lock().unwrap().remove(&aid);
        hive.external_wake_inflight.lock().unwrap().remove(&aid);
        hive.last_cli_wake_msgs.lock().unwrap().remove(&aid);
        hive.sent_ids.lock().unwrap().remove(&format!("ext_sweep:{aid}"));
    }
}
pub(crate) fn clear_external_active(hive: &Hive, aid: i64) {
    if aid <= 0 { return; }
    let ts = now(); hive.external_active.lock().unwrap().remove(&aid);
    let mut g = hive.coordinator_leases.lock().unwrap();
    match g.get_mut(&aid) { Some((_, true, seen)) => { *seen = (*seen).min(ts.saturating_sub(165_000)); } Some((_, false, _)) => { g.remove(&aid); hive.coordinator_meta.lock().unwrap().remove(&aid); } None => { hive.coordinator_meta.lock().unwrap().remove(&aid); } }
}
pub(crate) fn active_coordinator(hive: &Hive, aid: i64) -> Option<(String, bool)> {
    if aid <= 0 { return None; }
    let (ts, mut g) = (now(), hive.coordinator_leases.lock().unwrap());
    match g.get(&aid) { Some((rt, p, seen)) if ts.saturating_sub(*seen) <= LEASE_TTL_MS => Some((rt.clone(), *p)), Some(_) => { g.remove(&aid); hive.coordinator_meta.lock().unwrap().remove(&aid); None } None => None }
}
pub(crate) fn attach_coordinator_lease(hive: &Hive, row: &mut Value, aid: i64) {
    if let Some((coord, primary)) = active_coordinator(hive, aid) {
        row["active_coordinator"] = json!(coord); row["coordinator_primary"] = json!(primary);
        if let Some(k) = hive.coordinator_meta.lock().unwrap().get(&aid).map(|m| m.kind.clone()).filter(|k| !k.is_empty()) { row["coordinator_kind"] = json!(k); }
    }
}
pub(crate) fn annotate_session_coordinators(hive: &Hive, rows: &mut [Value]) {
    if hive.coordinator_leases.lock().unwrap().is_empty() { return; }
    for r in rows { let aid = r["agent_id"].as_i64().filter(|&a| a > 0).or_else(|| ops::resolve_session_agent(hive, &s(&r["agent_name"])).map(|(a, _)| a)).unwrap_or(0); attach_coordinator_lease(hive, r, aid); }
}
pub(crate) fn annotate_inspect_coordinator(hive: &Hive, mut v: Value) -> Value {
    if hive.coordinator_leases.lock().unwrap().is_empty() { return v; }
    if let Some(aid) = v["task"]["agent_id"].as_i64().filter(|&a| a > 0) { attach_coordinator_lease(hive, &mut v["task"], aid); }
    if let Some(aid) = v["worker"]["id"].as_i64().filter(|&a| a > 0) { attach_coordinator_lease(hive, &mut v["worker"], aid); }
    if let Some(ws) = v["workers"].as_array_mut() { for w in ws { if let Some(aid) = w["id"].as_i64().filter(|&a| a > 0) { attach_coordinator_lease(hive, w, aid); } } }
    v
}
pub(crate) fn annotate_task(row: &mut Value) { let ext = crate::api::is_external_session_row(row["agent_id"].as_i64().unwrap_or(0), &s(&row["agent_role"]), &s(&row["mode"])); row["can_transfer_to_hive"] = json!(ext); row["can_transfer_to_external"] = json!(!ext); }
pub(crate) fn annotate_sessions(rows: &mut [Value]) { for r in rows { annotate_task(r); } }

pub(crate) fn claim_inbox_lease(hive: &Hive, aid: i64, req: &Req, peek: bool) -> Result<String, String> {
    let (rt, primary, rk, prov, cont) = (req.q("runtime").trim(), req.q("primary") == "1", req.q("kind").trim().to_ascii_lowercase(), req.q("provider").trim(), req.q("continuation") == "1");
    if aid <= 0 || rt.is_empty() { return Ok(String::new()); }
    if hive.is_hive_managed_worker(aid) || hive.is_worker_running(aid) { return Err("hive:worker".into()); }
    let (session_bare, saved_thr) = hive.db.get("select coalesce(name,'') as name, coalesce(thread,'') as thread from agents where id=?", args!(aid)).map(|r| {
        let nm = s(&r["name"]); (nm.split_once(':').map(|(_, b)| b.trim().to_string()).unwrap_or_else(|| nm.trim().to_string()), s(&r["thread"]).trim().to_string())
    }).unwrap_or_default();
    let is_watcher = peek && rk.is_empty() && prov.is_empty() && !session_bare.is_empty() && rt == session_bare;
    let is_cont = cont || (!saved_thr.is_empty() && rt == saved_thr && !session_bare.is_empty() && rt != session_bare);
    let eff_kind = if !rk.is_empty() { rk.clone() } else if is_watcher { "watcher".into() } else if primary { "desktop".into() } else { "cli".into() };
    let (ts, mut persist_thr) = (now(), Option::<String>::None);
    let res = {
        let (mut leases, mut metas) = (hive.coordinator_leases.lock().unwrap(), hive.coordinator_meta.lock().unwrap());
        if leases.len() > 256 { leases.retain(|k, (_, _, seen)| { let ok = ts.saturating_sub(*seen) <= LEASE_TTL_MS; if !ok { metas.remove(k); } ok }); }
        let active = leases.get(&aid).filter(|(_, _, seen)| ts.saturating_sub(*seen) <= LEASE_TTL_MS).cloned();
        let take = |leases: &mut std::collections::HashMap<i64, (String, bool, i64)>, metas: &mut std::collections::HashMap<i64, CoordinatorMeta>, persist: &mut Option<String>, p: bool, wo: bool, keep_alias: bool| {
            leases.insert(aid, (rt.to_string(), p, ts));
            let mut aliases = HashSet::new();
            if (keep_alias || is_cont) && !session_bare.is_empty() { aliases.insert(session_bare.clone()); }
            metas.insert(aid, CoordinatorMeta { kind: eff_kind.clone(), watcher_only: wo, aliases });
            if p && is_cont && !session_bare.is_empty() && rt != session_bare && saved_thr != rt { *persist = Some(rt.to_string()); }
            Ok(rt.to_string())
        };
        if let Some((holder, hp, _)) = active {
            let (alias_hit, watcher_only) = metas.get(&aid).map(|m| (m.aliases.contains(rt), m.watcher_only)).unwrap_or((false, false));
            if holder == rt || alias_hit {
                leases.insert(aid, (holder.clone(), if !is_watcher && primary { true } else { hp }, ts));
                let meta = metas.entry(aid).or_default();
                if !is_watcher {
                    meta.watcher_only = false;
                    if !rk.is_empty() { meta.kind = rk; }
                    if is_cont && !session_bare.is_empty() { meta.aliases.insert(session_bare.clone()); }
                }
                Ok(holder)
            } else if is_watcher {
                leases.insert(aid, (holder.clone(), hp, ts));
                metas.entry(aid).or_default().aliases.insert(rt.to_string());
                Ok(holder)
            } else if (watcher_only && holder == session_bare && (primary || is_cont)) || (primary && (rk.is_empty() || rk == "desktop") && is_cont && holder == session_bare) {
                take(&mut leases, &mut metas, &mut persist_thr, primary, false, true)
            } else if hp || !primary { Err(holder) } else { take(&mut leases, &mut metas, &mut persist_thr, true, false, false) }
        } else { take(&mut leases, &mut metas, &mut persist_thr, primary, is_watcher, false) }
    };
    if let Some(thr) = persist_thr { hive.db.run("update agents set thread=?, updated=? where id=?", args!(thr, ts, aid)); }
    if let Err(holder) = res {
        if !primary {
            let requeue = { let mut wm = hive.last_cli_wake_msgs.lock().unwrap(); match wm.get(&aid) { Some((at, _)) if ts.saturating_sub(*at) <= 60_000 => wm.remove(&aid).map(|(_, ids)| ids), _ => None } };
            if let Some(ids) = requeue { for mid in ids { hive.db.run("update messages set seen=0 where id=? and seen=1", args!(mid)); } hive.bump(); hive.queue_mac_inbox_dirty_for_agent(aid); }
        }
        return Err(holder);
    }
    res
}

pub(crate) fn handle_inbox(hive: &Arc<Hive>, req: &Req) -> Res {
    let tid = req.q("task").parse::<i64>().unwrap_or(0);
    let aid = if tid > 0 { hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0) } else { ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0) };
    let (runtime, peek) = (req.q("runtime").trim(), req.q("peek") == "1" || req.q("consume") == "0");
    let inbox_tasks = || hive.db.all("select id,title,status,coalesce(assignee,'agent') as assignee from tasks where agent_id=? and status in ('open','working','idle','needs','waiting_on')", args!(aid));
    let fenced_res = |err: String| Res::json(&json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"hive:worker","ownership_transferred":true,"error":err}));
    if aid > 0 {
        if let Err(err) = hive.fence_external_agent(aid) {
            return fenced_res(err);
        }
    }
    let active_coord = if aid > 0 && !runtime.is_empty() { match claim_inbox_lease(hive, aid, req, peek) { Ok(h) => Some(h), Err(h) => return Res::json(&json!({"messages":[],"tasks":if h == "hive:worker" { vec![] } else { inbox_tasks() },"coordinator_conflict":true,"active_coordinator":h,"ownership_transferred":h == "hive:worker"})) } } else { None };
    let wait_secs = req.q("wait").parse::<u64>().unwrap_or(0).min(30);
    if aid > 0 { let (p, m, e) = (req.q("provider").trim(), req.q("model").trim(), req.q("effort").trim()); if !p.is_empty() || !m.is_empty() || !e.is_empty() { hive.sync_external_agent_meta(aid, p, m, e); } }
    enum PollWake { Rows(Vec<Value>), Fenced(String) }
    let fetch_unread = || {
        if let Err(err) = hive.fence_external_agent(aid) { return Some(PollWake::Fenced(err)); }
        let r = hive.db.all("select id,to_agent as agent_id,to_task as task_id,text,at,seen from messages where to_agent=? and kind='inbox' and seen=0 order by id", args!(aid));
        (!r.is_empty()).then_some(PollWake::Rows(r))
    };
    let rows = if aid > 0 && wait_secs > 0 {
        match hive.wait_until(wait_secs * 1000, fetch_unread) {
            Some(PollWake::Fenced(err)) => return fenced_res(err),
            Some(PollWake::Rows(r)) => r,
            None => {
                if let Err(err) = hive.fence_external_agent(aid) { return fenced_res(err); }
                Vec::new()
            }
        }
    } else if aid > 0 {
        match fetch_unread() {
            Some(PollWake::Fenced(err)) => return fenced_res(err),
            Some(PollWake::Rows(r)) => r,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    if aid > 0 && wait_secs == 0 && !peek { if req.q("idle") == "1" && rows.is_empty() { hive.external_idle(aid); } else { hive.external_check_in(aid); } }
    if !peek && !rows.is_empty() { for r in &rows { if let Some(mid) = r["id"].as_i64() { hive.db.run("update messages set seen=1 where id=?", args!(mid)); } } hive.bump(); }
    let mut body = json!({"messages":rows,"tasks":inbox_tasks()});
    if let Some(holder) = active_coord { body["active_coordinator"] = json!(holder); }
    Res::json(&body)
}

pub(crate) fn continuity_prompt(hive: &Hive, agent_id: i64, sid: &str, folder: &str, msgs: &[String]) -> String {
    let (f_in, f_arg) = if folder.is_empty() { (String::new(), String::new()) } else { (format!(" in folder \"{folder}\""), format!(", folder=\"{folder}\"")) };
    let mut out = format!("[Hive Seamless Continuation] Continuing Hive session \"{sid}\"{f_in}. Always pass session=\"{sid}\"{f_arg} to every hive_hive MCP tool (add_tasks, end_tasks, ui, ask_owner, task_status) so all updates stay in this exact session.\n");
    let recent = if agent_id > 0 { hive.db.all("select id, status, title, substr(coalesce(nullif(outcome,''),nullif(need,''),progress,''),1,160) as note from tasks where agent_id=? and status!='dropped' and coalesce(quote,'')!='Imported session' order by id desc limit 8", args!(agent_id)) } else { Vec::new() };
    if !recent.is_empty() { out += "\nRecent Hive tasks in this session:\n"; for r in recent.iter().rev() { let n = s(&r["note"]).replace('\n', " "); out += &format!("- #{} [{}] {}{}\n", r["id"], s(&r["status"]), s(&r["title"]), if n.trim().is_empty() { String::new() } else { format!(" — {}", short(n.trim(), 140)) }); } }
    if msgs.is_empty() { out } else { format!("{out}\nNew owner message(s) from Hive to address right now:\n{}\n", msgs.join("\n")) }
}

fn new_uuid_v4() -> String { let h = crate::api::random(16); if h.len() < 32 { return format!("hive-{}", now()); } format!("{}-{}-4{}-{:02x}{}-{}", &h[0..8], &h[8..12], &h[13..16], (u8::from_str_radix(&h[16..18], 16).unwrap_or(0x80) & 0x3f) | 0x80, &h[18..20], &h[20..32]) }
fn norm_harness(raw: &str) -> Option<&'static str> { match raw.trim().to_ascii_lowercase().as_str() { "antigravity" | "agy" => Some("antigravity"), "claude" | "claude-code" | "claude_code" => Some("claude"), "codex" => Some("codex"), _ => None } }
fn extract_uuid(a: &str, b: &str) -> Option<String> { [a, b].into_iter().find_map(|c| { let (p, r) = c.trim().split_once(':')?; let sid = r.trim(); (matches!(p.to_ascii_lowercase().as_str(), "antigravity" | "claude" | "codex" | "cursor" | "gemini") && !sid.is_empty() && sid.len() <= 96 && sid.bytes().all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_'))).then(|| sid.to_string()) }) }
fn counts(hive: &Hive, aid: i64, tid: i64) -> (i64, i64) { (hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0), hive.db.get("select count(*) as n from log where agent_id=? or task_id=?", args!(aid, tid)).and_then(|r| r["n"].as_i64()).unwrap_or(0)) }
fn resolve_target(hive: &Hive, raw_id: &str, b: &Value) -> Result<(i64, i64), String> {
    let raw = raw_id.trim();
    if let Some(n) = raw.parse::<i64>().ok().filter(|&n| n > 0) {
        if let Some(t) = hive.db.get("select id, coalesce(agent_id,0) as aid from tasks where id=?", args!(n)) { return Ok((t["aid"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(n))); }
        if let Some(a) = hive.db.get("select id, coalesce(task_id,0) as tid from agents where id=?", args!(n)) { let aid = a["id"].as_i64().unwrap_or(n); return Ok((aid, a["tid"].as_i64().filter(|&x| x > 0).or_else(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).unwrap_or(0))); }
    }
    if let Some(aid) = b["agent_id"].as_i64().filter(|&n| n > 0) { if let Some(a) = hive.db.get("select id, coalesce(task_id,0) as tid from agents where id=?", args!(aid)) { return Ok((aid, a["tid"].as_i64().unwrap_or(0))); } }
    if !raw.is_empty() {
        let (ra, bare) = crate::db::ops::session_args(raw);
        let sql = format!("select a.id, coalesce((select t.id from tasks t where t.agent_id=a.id and t.status!='dropped' order by case t.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, t.id desc limit 1), coalesce(a.task_id,0)) as tid from agents a where {} order by a.id desc limit 1", crate::db::ops::SESSION_NAME_SQL);
        if let Some(r) = hive.db.get(&sql, args!(ra, bare)) { return Ok((r["id"].as_i64().unwrap_or(0), r["tid"].as_i64().unwrap_or(0))); }
    }
    Err("Session not found.".into())
}
fn session_meta(hive: &Hive, aid: i64, tid: i64, req_folder: &str) -> (String, String, String) {
    let (mut folder, mut proj, mut orig) = (crate::db::canonical_folder(req_folder), String::new(), String::new());
    for r in hive.db.all("select t.project, r.context from tasks t left join requests r on r.id=t.request_id where (?1>0 and t.agent_id=?1) or t.id=?2 order by case when t.id=?2 then 0 else 1 end, t.id desc limit 12", args!(aid, tid)) {
        if proj.is_empty() { let p = s(&r["project"]).trim().to_string(); if !p.is_empty() { proj = p; } }
        if let Ok(ctx) = serde_json::from_str::<Value>(&s(&r["context"])) {
            if folder.is_empty() { let f = crate::db::canonical_folder(&s(&ctx["folder"])); if !f.is_empty() { folder = f; } }
            if orig.is_empty() { let o = s(&ctx["original_external_agent"]).trim().to_string(); if !o.is_empty() { orig = o; } }
        }
    }
    if folder.is_empty() && !proj.is_empty() { if let Some(p) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(path)!=''", args!(proj.clone())) { folder = crate::db::canonical_folder(&s(&p["path"])); } }
    if proj.is_empty() && !folder.is_empty() { proj = ops::resolve_project(hive, &folder, ""); }
    if !proj.is_empty() {
        let canon = crate::hive::project_lead::canonical_project_slug(hive, &proj);
        if !canon.is_empty() { proj = canon; }
    }
    (folder, proj, orig)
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
    if slug.is_empty() && !folder.is_empty() {
        slug = hive_protocol::infer_project(&folder);
    }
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
        if !local_src.is_empty() && local_src != vm_path {
            p.push(("local_folder", json!(local_src)));
        }
        patch_requests(hive, aid, tid, "", &p);
    };
    // Already pointing at a live local path on this Cloud VM (e.g. /opt/hive or /var/lib/hive/work/<slug>).
    if std::path::Path::new(&folder).is_dir() || (slug.eq_ignore_ascii_case("hive") && vm_dir.is_dir()) {
        rebind(if folder != vm_path { &folder } else { "" });
        let warnings = if hive.is_stub() { vec![] } else { check_vm_cli_warnings(&vm_dir, "") };
        return json!({"status": "already_on_vm", "vm_path": vm_path, "local_folder": if folder != vm_path { folder } else { String::new() }, "warnings": warnings});
    }
    // Remote Mac/device path — attempt live mirror from online Mac node.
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
fn handoff_summary(hive: &Hive, aid: i64, tid: i64, header: &str, pending: &[String]) -> String {
    let mut out = format!("{header}\n");
    let tasks = hive.db.all("select id, status, title, substr(coalesce(nullif(outcome,''),nullif(need,''),progress,''),1,200) as note from tasks where ((?1>0 and agent_id=?1) or id=?2) and status!='dropped' and coalesce(quote,'')!='Imported session' order by id asc", args!(aid, tid));
    let fmt = |t: &Value| { let n = s(&t["note"]).replace('\n', " "); format!("- #{} [{}] {}{}\n", t["id"], s(&t["status"]), short(s(&t["title"]).trim(), 120), if n.trim().is_empty() { String::new() } else { format!(" — {}", short(n.trim(), 160)) }) };
    let (open, done): (Vec<_>, Vec<_>) = tasks.iter().partition(|t| s(&t["status"]) != "done");
    if !open.is_empty() { out += "\nOpen / active tasks:\n"; for t in open.iter().take(12) { out += &fmt(t); } }
    if !done.is_empty() { out += "\nRecently completed tasks:\n"; for t in done.iter().rev().take(8).rev() { out += &fmt(t); } }
    let mut logs = hive.db.all("select who, text from log where (agent_id=? or task_id=?) and who in ('owner','agent','done','needs you') order by id desc limit 6", args!(aid, tid)); logs.reverse();
    if !logs.is_empty() { out += "\nRecent conversation:\n"; for l in &logs { let t = s(&l["text"]).replace('\n', " "); if !t.trim().is_empty() { out += &format!("- {}: {}\n", s(&l["who"]), short(t.trim(), 240)); } } }
    if !pending.is_empty() { out += "\nPending messages received during transfer:\n"; for m in pending { out += &format!("- {}\n", short(m.trim(), 400)); } }
    out
}
fn patch_requests(hive: &Hive, aid: i64, tid: i64, agent_col: &str, patch: &[(&str, Value)]) {
    for r in hive.db.all("select distinct request_id from tasks where (agent_id=? or id=?) and request_id>0", args!(aid, tid)) {
        let rid = r["request_id"].as_i64().unwrap_or(0);
        let Some(row) = (rid > 0).then(|| hive.db.get("select context from requests where id=?", args!(rid))).flatten() else { continue };
        let mut ctx: Value = serde_json::from_str(&s(&row["context"])).unwrap_or_else(|_| json!({})); if !ctx.is_object() { ctx = json!({}); }
        if let Some(m) = ctx.as_object_mut() { for (k, v) in patch { m.insert((*k).to_string(), v.clone()); } }
        hive.db.run("update requests set agent=?, context=? where id=?", args!(agent_col, ctx.to_string(), rid));
    }
}
pub(crate) fn handle_transfer(hive: &Arc<Hive>, raw_id: &str, b: &Value) -> Res {
    let dir = s(&b["target"]).trim().to_ascii_lowercase();
    let dir = if !dir.is_empty() { dir } else { s(&b["direction"]).trim().to_ascii_lowercase() };
    let res = match dir.as_str() { "hive" | "to_hive" => transfer_to_hive(hive, raw_id, b), "external" | "to_external" => transfer_to_external(hive, raw_id, b), _ => Err("Target must be `hive` or `external`.".into()) };
    match res { Ok(v) => Res::json(&v), Err(e) => Res::err(if e == "Session not found." { 404 } else { 400 }, &e) }
}
fn cascade_subagents_to_hive_cloud(
    hive: &Arc<Hive>,
    aid: i64,
    tid: i64,
    (wk, prov, mdl, eff): (&str, &str, &str, &str),
    edit_dev: &str,
    ts: i64,
) -> usize {
    let children = hive.non_done_child_subagents(tid, aid, true);
    let mut moved = 0usize;
    for ch in &children {
        let ctid = ch["id"].as_i64().unwrap_or(0);
        let crid = ch["request_id"].as_i64().unwrap_or(0);
        let caid = ch["agent_id"].as_i64().unwrap_or(0);
        if ctid <= 0 { continue; }
        let mut cnodes = crate::hive::list(&ch["nodes"]);
        if !cnodes.iter().any(|n| n == "vm") { cnodes.insert(0, "vm".into()); }
        if !edit_dev.is_empty() && !cnodes.iter().any(|n| n == edit_dev) { cnodes.push(edit_dev.to_string()); }
        let cnj = json!(cnodes).to_string();
        let is_ext = s(&ch["agent_role"]) == "external" || s(&ch["agent_kind"]) == "claude" || s(&ch["mode"]) == "external";
        if is_ext {
            if caid > 0 {
                hive.kill_running(caid);
                clear_lease_hard(hive, caid);
                hive.bump_runner_epoch(caid);
                hive.db.run(
                    "update agents set role='subagent', kind=?, model=case when trim(coalesce(model,''))='' then ? else model end, effort=case when trim(coalesce(effort,''))='' then ? else effort end, thread=NULL, tools='', updated=? where id=?",
                    args!(wk, mdl, eff, ts, caid),
                );
            }
            hive.db.run(
                "update tasks set mode='direct', provider=?, model=case when trim(coalesce(model,''))='' then ? else model end, effort=case when trim(coalesce(effort,''))='' then ? else effort end, nodes=?, updated=? where id=?",
                args!(prov, mdl, eff, cnj, ts, ctid),
            );
        } else {
            hive.db.run("update tasks set nodes=?, updated=? where id=?", args!(cnj, ts, ctid));
        }
        if crid > 0 {
            if let Some(rrow) = hive.db.get("select context from requests where id=?", args!(crid)) {
                let mut ctx: Value = serde_json::from_str(&s(&rrow["context"])).unwrap_or_else(|_| json!({}));
                if !ctx.is_object() { ctx = json!({}); }
                if let Some(m) = ctx.as_object_mut() {
                    m.insert("execution_target".into(), json!("vm"));
                    m.insert("edit_on_device".into(), json!(edit_dev));
                    m.insert("transferred_to".into(), json!("hive"));
                    m.insert("transferred_at".into(), json!(ts));
                }
                hive.db.run("update requests set agent='', context=? where id=?", args!(ctx.to_string(), crid));
            }
        }
        hive.log(caid, ctid, 0, "hive", "Moved subagent to 24/7 Cloud VM with parent session.");
        moved += 1;
    }
    moved
}

fn preserve_session_title(hive: &Hive, aid: i64, tid: i64, proj: &str, ts: i64) {
    if aid <= 0 { return; }
    let existing = hive.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid)).map(|r| s(&r["st"])).unwrap_or_default();
    if !existing.trim().is_empty() { return; }
    let raw_title = hive.db.get(
        "select title from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status!='dropped' and title is not null and trim(title)!='' order by case when lower(trim(title)) not like 'acknowledge server-restart%' and lower(trim(title)) not like 'acknowledge restart%' then 0 else 1 end, case when title not like '%??%' and substr(trim(title),-1)!='?' then 0 else 1 end, coalesce(nullif(at,0), id) asc, id asc limit 1",
        args!(aid),
    ).or_else(|| (tid > 0).then(|| hive.db.get("select title from tasks where id=?", args!(tid))).flatten())
        .map(|r| s(&r["title"])).unwrap_or_default();
    if raw_title.trim().is_empty() { return; }
    let task_count = hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(assignee,'agent')!='owner'", args!(aid))
        .and_then(|r| r["n"].as_i64()).unwrap_or(1);
    let p_lbl = if proj.trim().is_empty() { String::new() } else {
        hive.db.get("select title from projects where lower(slug)=lower(?)", args!(proj)).map(|r| s(&r["title"])).unwrap_or_default()
    };
    let canon = crate::hive::session_naming::resolve_agent_session_title("", &raw_title, proj, &p_lbl, task_count);
    if !canon.trim().is_empty() && canon != "Agent Session" {
        hive.db.run("update agents set session_title=?, updated=? where id=? and trim(coalesce(session_title,''))=''", args!(canon, ts, aid));
    }
}

pub(crate) fn transfer_to_hive(hive: &Arc<Hive>, raw_id: &str, b: &Value) -> Result<Value, String> {
    let ((mut aid, mut tid), ts) = (resolve_target(hive, raw_id, b)?, now());
    let (folder, proj, orig_ext) = session_meta(hive, aid, tid, &s(&b["folder"]));
    let explicit_edit_dev = {
        let raw = s(&b["edit_on_device"]).trim().to_ascii_lowercase();
        if !raw.is_empty() {
            raw
        } else if b["edit_on_device"].as_bool() == Some(true) {
            hive.db.all("select kind from nodes where kind in ('mac','windows') order by seen desc limit 1", &[])
                .first().map(|r| s(&r["kind"])).unwrap_or_default()
        } else {
            String::new()
        }
    };
    let (name, wk, prov, mdl, eff, summary, tc, lc, subagents_moved, rp, edit_dev) = {
        let _lock = hive.assignments.lock().unwrap();
        let cur = (aid > 0).then(|| hive.db.get("select * from agents where id=?", args!(aid))).flatten();
        if let Some(ref a) = cur {
            if s(&a["role"]) != "external" && s(&a["kind"]) != "claude" {
                let eng = hive.resolve_engine(&s(&b["provider"])).or_else(|_| hive.resolve_engine(""));
                let (c_prov, c_wk) = eng.as_ref().map(|e| (Hive::engine_id(e).to_string(), Hive::worker_kind_for(e).to_string())).unwrap_or_else(|_| (hive.engine_name().to_string(), s(&a["kind"])));
                clear_lease_hard(hive, aid);
                hive.db.run("update messages set seen=1 where to_agent=? and kind='inbox' and seen=0", args!(aid));
                hive.db.run("update tasks set mode='direct' where agent_id=? and mode='external'", args!(aid));
                hive.db.run("update tasks set status='idle', needs_is_error=0, needs_kind='', why=null, need=null, progress='', updated=? where agent_id=? and status='needs' and coalesce(needs_is_error,0)=1 and coalesce(why,'') like 'Saved your reply in Hive%'", args!(ts, aid));
                if !proj.is_empty() {
                    hive.db.run("update projects set node='vm', default_nodes='[\"vm\"]', updated=? where lower(slug)=lower(?)", args!(ts, proj.clone()));
                }
                patch_requests(hive, aid, tid, "", &[("execution_target", json!("vm")), ("edit_on_device", json!(explicit_edit_dev.clone()))]);
                let moved = cascade_subagents_to_hive_cloud(hive, aid, tid, (&c_wk, &c_prov, &s(&a["model"]), &s(&a["effort"])), &explicit_edit_dev, ts);
                let ws_sync = if explicit_edit_dev.is_empty() {
                    sync_workspace_to_cloud_vm(hive, aid, tid, &proj, &folder)
                } else {
                    json!({"status": "skipped", "reason": "edit_on_device", "warnings": []})
                };
                let eff_folder = { let vp = s(&ws_sync["vm_path"]); if !vp.is_empty() { vp } else { folder.clone() } };
                let warnings = ws_sync["warnings"].as_array().cloned().unwrap_or_default();
                let (tc, lc) = counts(hive, aid, tid);
                let mut msg = if moved > 0 {
                    format!("Session is already managed by Hive, and {moved} subagent(s) moved to Cloud.")
                } else if s(&ws_sync["status"]) == "synced" {
                    format!("Workspace mirrored to Cloud VM (`{eff_folder}`).")
                } else {
                    "Session is already managed by Hive.".into()
                };
                if let Some(first_w) = warnings.first().and_then(Value::as_str) { msg.push(' '); msg.push_str(first_w); }
                hive.bump();
                return Ok(json!({"ok":true,"already":true,"target":"hive","agent_id":aid,"task_id":tid,"name":s(&a["name"]),"role":s(&a["role"]),"kind":s(&a["kind"]),"folder":eff_folder,"project":proj,"tasks_preserved":tc,"logs_preserved":lc,"subagents_moved":moved,"workspace_sync":ws_sync,"warnings":warnings,"message":msg,"can_transfer_to_hive":false,"can_transfer_to_external":true}));
            }
        }
        if tid <= 0 && aid > 0 { tid = hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by case status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64()).unwrap_or(0); }
        let trow = (tid > 0).then(|| hive.db.get("select * from tasks where id=?", args!(tid))).flatten();
        let eng = hive.resolve_engine(&{ let p = s(&b["provider"]); if !p.trim().is_empty() { p } else { trow.as_ref().map(|t| s(&t["provider"])).unwrap_or_default() } }).or_else(|_| hive.resolve_engine(""))?;
        let (prov, wk) = (Hive::engine_id(&eng).to_string(), Hive::worker_kind_for(&eng).to_string());
        let (res_m, eff) = hive.resolve_worker_selection(&eng, &{ let m = s(&b["model"]); if !m.trim().is_empty() { m } else { cur.as_ref().map(|a| s(&a["model"])).unwrap_or_default() } }, &{ let e = s(&b["effort"]); if !e.trim().is_empty() { e } else { cur.as_ref().map(|a| s(&a["effort"])).unwrap_or_default() } }).or_else(|_| hive.resolve_worker_selection(&eng, "", ""))?;
        let mdl = crate::hive::model_family(&eng, &res_m).to_string();
        let name = if let Some(ref a) = cur { s(&a["name"]) } else {
            let nm = trow.as_ref().map(|t| short(&s(&t["title"]), 60)).filter(|x| !x.is_empty()).unwrap_or_else(|| format!("session-{tid}"));
            aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,'worker',?,'idle',?,?,?,?)", args!(tid, wk.clone(), nm.clone(), ts, ts, mdl.clone(), eff.clone()));
            if tid > 0 { hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid)); } nm
        };
        hive.kill_running(aid);
        clear_lease_hard(hive, aid);
        let epoch = hive.bump_runner_epoch(aid);
        let mut pending = Vec::new();
        for r in hive.db.all("select id, text from messages where to_agent=? and kind='inbox' and seen=0 order by id asc", args!(aid)) { if let Some(mid) = r["id"].as_i64() { hive.db.run("update messages set seen=1 where id=?", args!(mid)); } let t = s(&r["text"]); if !t.trim().is_empty() { pending.push(t); } }
        hive.db.run("update tasks set status='idle', needs_is_error=0, needs_kind='', why=null, need=null, progress='', updated=? where agent_id=? and status='needs' and coalesce(needs_is_error,0)=1 and coalesce(why,'') like 'Saved your reply in Hive%'", args!(ts, aid));
        let from_lbl = name.split_once(':').map(|(p, _)| p).filter(|p| !p.is_empty()).unwrap_or("external harness");
        let summary = handoff_summary(hive, aid, tid, &format!("Transferred from {from_lbl} -> Hive ({prov}) | session={name} | project={proj} | folder={folder}"), &pending);
        let (up, want) = (s(&b["prompt"]).trim().to_string(), b["resume"] == true || !s(&b["prompt"]).trim().is_empty() || !pending.is_empty());
        let ag_st = if want { "working" } else if hive.db.get("select 1 from tasks where agent_id=? and status in ('open','working','idle','needs','queued','waiting_on') limit 1", args!(aid)).is_some() { "idle" } else { "done" };
        preserve_session_title(hive, aid, tid, &proj, ts);
        hive.db.run("update agents set role='worker', kind=?, model=?, effort=?, thread=NULL, tools='', task_id=case when ?>0 then ? else task_id end, status=?, updated=? where id=?", args!(wk.clone(), mdl.clone(), eff.clone(), tid, tid, ag_st, ts, aid));
        let mut nodes = trow.as_ref().map(|t| crate::hive::list(&t["nodes"])).unwrap_or_default(); if !nodes.iter().any(|n| n == "vm") { nodes.insert(0, "vm".into()); }
        let edit_dev = explicit_edit_dev;
        if !edit_dev.is_empty() && !nodes.iter().any(|n| n == &edit_dev) { nodes.push(edit_dev.clone()); }
        if !folder.is_empty() && hive.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&folder, &r.to_string_lossy())) && !nodes.iter().any(|n| n == "hive") { nodes.push("hive".into()); }
        let nj = json!(nodes).to_string();
        if tid > 0 {
            hive.db.run("update tasks set mode=case when coalesce(mode,'') in ('','external','worker') then 'direct' else mode end, provider=?, model=case when trim(coalesce(model,''))='' or status!='done' then ? else model end, effort=case when trim(coalesce(effort,''))='' or status!='done' then ? else effort end, nodes=? where id=?", args!(prov.clone(), mdl.clone(), eff.clone(), nj.clone(), tid));
            hive.db.run("update tasks set mode='checklist', provider=case when status!='done' then ? else provider end, nodes=? where agent_id=? and id!=? and coalesce(mode,'')='external'", args!(prov.clone(), nj, aid, tid));
            if want { hive.db.run("update tasks set status='working', needs_kind='', why=null, need=null, progress='Transferred to Hive — resuming…', updated=? where id=? and status!='dropped' and not (status='done' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(ts, tid)); } else { hive.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working' and not (coalesce(mode,'worker') in ('checklist','external') and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(ts, aid)); }
        }
        hive.db.run("update tasks set mode='direct' where agent_id=? and mode='external'", args!(aid));
        let orig = if !orig_ext.is_empty() { orig_ext } else if name.contains(':') { name.clone() } else { String::new() };
        let mut patch = vec![("folder", json!(folder.clone())), ("project", json!(proj.clone())), ("execution_target", json!("vm")), ("edit_on_device", json!(edit_dev.clone())), ("transferred_to", json!("hive")), ("transferred_at", json!(ts))];
        if !orig.is_empty() { patch.push(("original_external_agent", json!(orig))); }
        patch_requests(hive, aid, tid, "", &patch);
        if !proj.is_empty() {
            hive.db.run("update projects set node='vm', default_nodes='[\"vm\"]', updated=? where lower(slug)=lower(?)", args!(ts, proj.clone()));
        }
        let subagents_moved = cascade_subagents_to_hive_cloud(hive, aid, tid, (&wk, &prov, &mdl, &eff), &edit_dev, ts);
        if tid > 0 { hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'handoff',1,?,1)", args!(ts, aid, tid, &summary)); }
        let sub_note = if subagents_moved > 0 { format!(" {subagents_moved} subagent(s) also moved to Cloud.") } else { String::new() };
        hive.log(aid, tid, 0, "hive", &format!("Transferred session from {from_lbl} into Hive-native worker ({prov} · {mdl}); external runners fenced (epoch {epoch}). All tasks, logs, and history preserved.{sub_note}"));
        hive.log(aid, tid, 0, "handoff", &summary);
        let (tc, lc) = counts(hive, aid, tid);
        let rp = if !up.is_empty() { Some(up) } else if !pending.is_empty() { Some(format!("Continue this transferred session and address pending owner message(s):\n{}", pending.join("\n"))) } else if b["resume"] == true { Some("Session transferred cleanly into Hive. Review the handoff context and continue open tasks.".into()) } else { None };
        (name, wk, prov, mdl, eff, summary, tc, lc, subagents_moved, rp, edit_dev)
    };
    let ws_sync = if edit_dev.is_empty() {
        sync_workspace_to_cloud_vm(hive, aid, tid, &proj, &folder)
    } else {
        json!({"status": "skipped", "reason": "edit_on_device", "warnings": []})
    };
    let eff_folder = { let vp = s(&ws_sync["vm_path"]); if !vp.is_empty() { vp } else { folder.clone() } };
    let warnings = ws_sync["warnings"].as_array().cloned().unwrap_or_default();
    let resumed = if let Some(prompt) = rp { hive.trigger_worker_turn(aid, prompt); true } else { false };
    hive.bump();
    let sync_note = if s(&ws_sync["status"]) == "synced" { format!(" Workspace synced to `{eff_folder}`.") } else { String::new() };
    let mut msg = if subagents_moved > 0 {
        format!("Transferred session into Hive ({prov}) — {tc} task(s) & history preserved, and {subagents_moved} subagent(s) moved to Cloud.{sync_note}")
    } else {
        format!("Transferred session into Hive ({prov}) — {tc} task(s) & history preserved.{sync_note}")
    };
    if let Some(first_w) = warnings.first().and_then(Value::as_str) { msg.push(' '); msg.push_str(first_w); }
    Ok(json!({"ok":true,"already":false,"target":"hive","agent_id":aid,"task_id":tid,"name":name,"role":"worker","kind":wk,"provider":prov,"model":mdl,"effort":eff,"folder":eff_folder,"project":proj,"tasks_preserved":tc,"logs_preserved":lc,"subagents_moved":subagents_moved,"workspace_sync":ws_sync,"warnings":warnings,"handoff_summary":summary,"resumed":resumed,"message":msg,"can_transfer_to_hive":false,"can_transfer_to_external":true}))
}
fn transfer_to_external(hive: &Arc<Hive>, raw_id: &str, b: &Value) -> Result<Value, String> {
    let ((mut aid, mut tid), ts) = (resolve_target(hive, raw_id, b)?, now());
    let (folder, proj, orig_ext) = session_meta(hive, aid, tid, &s(&b["folder"]));
    let (cur, trow) = ((aid > 0).then(|| hive.db.get("select * from agents where id=?", args!(aid))).flatten(), (tid > 0).then(|| hive.db.get("select * from tasks where id=?", args!(tid))).flatten());
    let raw_h = s(&b["harness"]);
    let harness = if !raw_h.trim().is_empty() { norm_harness(&raw_h).ok_or_else(|| format!("Unsupported harness '{}'. Use `antigravity`, `claude`, or `codex`.", raw_h.trim()))? } else { cur.as_ref().and_then(|a| s(&a["name"]).split_once(':').and_then(|(p, _)| norm_harness(p))).or_else(|| trow.as_ref().and_then(|t| norm_harness(&s(&t["provider"])))).unwrap_or("antigravity") };
    let (sid, ext_name, summary, tc, lc) = {
        let _lock = hive.assignments.lock().unwrap();
        if aid > 0 {
            hive.kill_running(aid);
            hive.bump_runner_epoch(aid);
            clear_lease_hard(hive, aid);
        }
        let sid = extract_uuid(&cur.as_ref().map(|a| s(&a["name"])).unwrap_or_default(), &orig_ext).unwrap_or_else(new_uuid_v4);
        let ext_name = format!("{harness}:{sid}");
        if aid <= 0 { aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'idle',?,?)", args!(tid, ext_name.clone(), ts, ts)); if tid > 0 { hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid)); } }
        else { if tid <= 0 { tid = hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64()).unwrap_or(0); } preserve_session_title(hive, aid, tid, &proj, ts); hive.db.run("update agents set role='external', kind='claude', name=?, thread=NULL, status='idle', task_id=case when ?>0 then ? else task_id end, updated=? where id=?", args!(ext_name.clone(), tid, tid, ts, aid)); }
        hive.db.run("update tasks set mode=case when coalesce(mode,'worker') in ('worker','direct','') then 'external' else mode end, provider=case when status!='done' then ? else provider end, status=case when status='working' then 'idle' else status end, updated=case when status='working' then ? else updated end where agent_id=?", args!(harness, ts, aid));
        patch_requests(hive, aid, tid, &ext_name, &[("folder", json!(folder.clone())), ("project", json!(proj.clone())), ("execution_target", json!("mac")), ("transferred_to", json!("external")), ("transferred_harness", json!(harness)), ("transferred_at", json!(ts)), ("original_external_agent", json!(ext_name.clone()))]);
        if !proj.is_empty() {
            hive.db.run("update projects set node='mac', default_nodes='[\"mac\"]', updated=? where lower(slug)=lower(?)", args!(ts, proj.clone()));
        }
        let summary = handoff_summary(hive, aid, tid, &format!("Transferred from Hive worker -> {harness} | session={ext_name} | project={proj} | folder={folder}"), &[]);
        hive.log(aid, tid, 0, "hive", &format!("Transferred session from Hive worker to external harness ({harness}, session {sid}). All tasks, logs, and history stay in sync."));
        let (tc, lc) = counts(hive, aid, tid);
        (sid, ext_name, summary, tc, lc)
    };
    if aid > 0 { hive.release_all(aid); }
    let resume_prompt = format!("{}\n{summary}", continuity_prompt(hive, aid, &sid, &folder, &[]));
    let cli_bin = match harness { "antigravity" => "agy", "claude" => "claude", "codex" => "codex", other => other };
    let cli_command = format!("{}HIVE_SESSION_OVERRIDE={} {cli_bin}", if folder.is_empty() { String::new() } else { format!("cd {} && ", Hive::shell_quote(&folder)) }, Hive::shell_quote(&ext_name));
    hive.bump();
    Ok(json!({"ok":true,"target":"external","harness":harness,"agent_id":aid,"task_id":tid,"session":sid,"name":ext_name,"role":"external","folder":folder,"project":proj,"tasks_preserved":tc,"logs_preserved":lc,"handoff_summary":summary,"resume_prompt":resume_prompt,"cli_command":cli_command,"wait_inbox_command":format!("hive wait-inbox {sid} --timeout 1200"),"message":format!("Transferred session to {harness} — resume command ready."),"can_transfer_to_hive":true,"can_transfer_to_external":false}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn mk(tag: &str) -> (Arc<Hive>, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("hive-sync-{tag}-{}", now())); std::fs::create_dir_all(&dir).unwrap();
        let h = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
        let tok = "sync-tok-123"; h.db.run("insert into tokens(hash, node, at) values(?,?,?)", args!(crate::api::hash(tok), "test", now())); (h, tok.into(), dir)
    }
    fn call(h: &Arc<Hive>, tok: &str, m: &str, p: &str, qs: &[(&str, &str)], b: Option<Value>) -> (u16, Value) {
        let r = crate::api::handle(h, Req { method: m.into(), path: p.into(), query: qs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), headers: [("host".into(), "127.0.0.1:8800".into()), ("authorization".into(), format!("Bearer {tok}"))].into_iter().collect(), body: b.map(|v| v.to_string().into_bytes()).unwrap_or_default(), peer: "127.0.0.1".into() });
        (r.status, serde_json::from_slice(&r.body).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&r.body)})))
    }
    #[test]
    fn seamless_continuation_and_wait_inbox_never_collide_while_competing_cli_conflicts_and_requeues() {
        let (hive, tok, dir) = mk("lease");
        let tid = hive.add_task(0, &json!({"title":"Live sync","quote":"q","mode":"external","agent":"antigravity:c307d1d0-parent","project":"hive"}));
        let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
        hive.external_idle(aid);
        // Bare wait-inbox heartbeat FIRST, then Desktop Seamless Continuation -> adopts lease, NO conflict!
        let (s0, r0) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "c307d1d0-parent"), ("primary", "1"), ("peek", "1")], None);
        assert_eq!((s0, r0.get("coordinator_conflict"), r0["active_coordinator"].as_str()), (200, None, Some("c307d1d0-parent")));
        let (s1, r1) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "4c7ad3f4-cont"), ("primary", "1"), ("kind", "desktop"), ("continuation", "1"), ("provider", "antigravity"), ("peek", "1")], None);
        assert_eq!((s1, r1.get("coordinator_conflict"), r1["active_coordinator"].as_str(), hive.db.get("select thread from agents where id=?", args!(aid)).unwrap()["thread"].as_str()), (200, None, Some("4c7ad3f4-cont"), Some("4c7ad3f4-cont")));
        // Follow-up bare wait-inbox heartbeat & MCP /api/tasks call -> NO conflict, holder stays 4c7ad3f4-cont!
        let (_, r2) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "c307d1d0-parent"), ("primary", "1"), ("peek", "1")], None);
        let (_, tv) = call(&hive, &tok, "GET", "/api/tasks", &[("session", "c307d1d0-parent")], None);
        assert_eq!((r2.get("coordinator_conflict"), r2["active_coordinator"].as_str(), tv[0]["active_coordinator"].as_str(), tv[0]["coordinator_kind"].as_str()), (None, Some("4c7ad3f4-cont"), Some("4c7ad3f4-cont"), Some("desktop")));
        // Competing headless CLI (`cli-xyz`, primary=0, kind=cli) MUST conflict AND zero-swallow requeue seen=1 -> seen=0!
        let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: keep desktop',1)", args!(now(), aid, tid));
        hive.last_cli_wake_msgs.lock().unwrap().insert(aid, (now(), vec![mid]));
        let (_, rc) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "cli-xyz"), ("primary", "0"), ("kind", "cli"), ("provider", "antigravity")], None);
        assert_eq!((rc["coordinator_conflict"].as_bool(), rc["active_coordinator"].as_str(), rc["messages"].as_array().unwrap().len(), hive.db.get("select seen from messages where id=?", args!(mid)).unwrap()["seen"].as_i64()), (Some(true), Some("4c7ad3f4-cont"), 0, Some(0)));
        // Direct Desktop Seamless Continuation takeover from active parent Desktop session -> NO conflict; unrelated Desktop -> CONFLICT!
        clear_lease_hard(&hive, aid);
        let (_, ro) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "c307d1d0-parent"), ("primary", "1"), ("kind", "desktop"), ("provider", "antigravity")], None);
        let (_, rn) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "4c7ad3f4-cont"), ("primary", "1"), ("kind", "desktop"), ("continuation", "1"), ("provider", "antigravity")], None);
        let (_, rx) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "other-desk-9"), ("primary", "1"), ("kind", "desktop"), ("provider", "antigravity")], None);
        assert_eq!((ro["active_coordinator"].as_str(), rn.get("coordinator_conflict"), rn["active_coordinator"].as_str(), rx["coordinator_conflict"].as_bool()), (Some("c307d1d0-parent"), None, Some("4c7ad3f4-cont"), Some(true)));
        std::fs::remove_dir_all(dir).ok();
    }
    #[test]
    fn two_way_session_transfer_preserves_agent_tasks_outcomes_logs_and_clears_leases() {
        let (hive, tok, dir) = mk("transfer");
        let repo = dir.join("my-repo"); std::fs::create_dir_all(&repo).unwrap();
        let folder = crate::db::canonical_folder(&repo.to_string_lossy());
        let sid = "c307d1d0-1111-4222-8333-444455556666";
        let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external','')", args!(now(), "mac", format!("antigravity:{sid}"), "Ship sync", json!({"folder": folder, "project": "my-repo"}).to_string()));
        let t1 = hive.add_task(req_id, &json!({"title":"Fix lease bug","quote":"Fix lease","mode":"external","agent":format!("antigravity:{sid}"),"project":"my-repo"}));
        let t2 = hive.add_task(req_id, &json!({"title":"Add transfer API","quote":"Add transfer","mode":"external","agent":format!("antigravity:{sid}"),"project":"my-repo"}));
        let aid = hive.db.get("select agent_id from tasks where id=?", args!(t1)).unwrap()["agent_id"].as_i64().unwrap();
        hive.end_task(t1, &json!({"done": true, "outcome": "Verified lease fix."})).unwrap();
        hive.log(aid, t2, req_id, "owner", "Transfer this into Hive.");
        let umid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: finish tests',0)", args!(now(), aid, t2));
        let _ = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1"), ("kind", "desktop"), ("peek", "1")], None);
        assert!(hive.active_coordinator(aid).is_some());
        // 1. External -> Hive: preserves exact agent_id, name, folder, ALL tasks/outcomes/logs, clears lease, runs natively in Hive!
        let (sh, rh) = call(&hive, &tok, "POST", &format!("/api/sessions/{t2}/transfer"), &[], Some(json!({"target": "hive"})));
        assert_eq!((sh, rh["ok"].as_bool(), rh["agent_id"].as_i64(), rh["role"].as_str(), rh["name"].as_str(), rh["folder"].as_str(), rh["tasks_preserved"].as_i64(), rh["resumed"].as_bool()), (200, Some(true), Some(aid), Some("worker"), Some(&format!("antigravity:{sid}") as &str), Some(folder.as_str()), Some(2), Some(true)));
        assert!(hive.active_coordinator(aid).is_none() && hive.db.get("select seen from messages where id=?", args!(umid)).unwrap()["seen"].as_i64() == Some(1) && rh["handoff_summary"].as_str().unwrap().contains("Verified lease fix.") && rh["handoff_summary"].as_str().unwrap().contains("finish tests"));
        let (ag_h, t1_r, t2_r) = (hive.db.get("select role, kind, name from agents where id=?", args!(aid)).unwrap(), hive.db.get("select agent_id, status, outcome, mode from tasks where id=?", args!(t1)).unwrap(), hive.db.get("select agent_id, mode from tasks where id=?", args!(t2)).unwrap());
        assert_eq!((ag_h["role"].as_str(), t1_r["agent_id"].as_i64(), t1_r["outcome"].as_str(), t1_r["mode"].as_str(), t2_r["mode"].as_str()), (Some("worker"), Some(aid), Some("Verified lease fix."), Some("checklist"), Some("direct")));
        assert_ne!(ag_h["kind"].as_str(), Some("claude"));
        assert_eq!(call(&hive, &tok, "POST", &format!("/api/tasks/{t2}/message"), &[], Some(json!({"text": "Run cargo test now"}))).0, 200);
        assert!(hive.db.get("select 1 from log where agent_id=? and who='model input' and instr(text,'Run cargo test now')>0", args!(aid)).is_some() && hive.db.get("select 1 from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).is_none());
        assert_eq!(call(&hive, &tok, "POST", &format!("/api/sessions/{t2}/transfer"), &[], Some(json!({"target": "hive"}))).1["already"].as_bool(), Some(true));
        // 2. Hive -> External (round-trip to Claude): preserves exact agent_id, UUID, tasks, logs; returns resume_prompt + cli_command!
        let (se, re) = call(&hive, &tok, "POST", &format!("/api/sessions/{t2}/transfer"), &[], Some(json!({"target": "external", "harness": "claude"})));
        assert_eq!((se, re["ok"].as_bool(), re["agent_id"].as_i64(), re["role"].as_str(), re["session"].as_str(), re["name"].as_str(), re["tasks_preserved"].as_i64()), (200, Some(true), Some(aid), Some("external"), Some(sid), Some(&format!("claude:{sid}") as &str), Some(2)));
        assert!(re["resume_prompt"].as_str().unwrap().contains(sid) && re["resume_prompt"].as_str().unwrap().contains(&folder) && re["cli_command"].as_str().unwrap().contains(&format!("HIVE_SESSION_OVERRIDE='claude:{sid}'")) && ops::resolve_session_agent(&hive, sid).map(|(a, _)| a) == Some(aid));
        assert_eq!(call(&hive, &tok, "GET", "/api/tasks", &[("session", sid)], None).1.as_array().unwrap().len(), 2);
        // 3. Hive-native session (no prior external UUID) -> External Antigravity mints valid 36-char UUID + validation errors!
        let ntid = hive.start_direct_session(&json!({"prompt": "Build UI", "folder": folder, "node": "mac"})).unwrap()["id"].as_i64().unwrap();
        let (sne, rne) = call(&hive, &tok, "POST", &format!("/api/sessions/{ntid}/transfer"), &[], Some(json!({"direction": "to_external", "harness": "antigravity"})));
        assert!(sne == 200 && rne["session"].as_str().unwrap().len() == 36 && rne["cli_command"].as_str().unwrap().contains("agy") && rne["message"].as_str().is_some_and(|m| !m.is_empty()) && ops::resolve_session_agent(&hive, rne["session"].as_str().unwrap()).is_some());
        assert_eq!((call(&hive, &tok, "POST", &format!("/api/sessions/{ntid}/transfer"), &[], Some(json!({"target": "mars"}))).0, call(&hive, &tok, "POST", &format!("/api/sessions/{ntid}/transfer"), &[], Some(json!({"target": "external", "harness": "bogus"}))).0, call(&hive, &tok, "POST", "/api/sessions/999999/transfer", &[], Some(json!({"target": "hive"}))).0), (400, 400, 404));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn dual_runner_transfer_fences_external_api_and_stale_native_mcp_tokens() {
        let (hive, tok, dir) = mk("fence");
        let sid = "6cc30e38-fd29-4164-bb87-1ae6f2d4161c";
        let ext_agent = format!("antigravity:{sid}");
        let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external','')", args!(now(), "mac", &ext_agent, "use vector deformer cuz you said it's much better", json!({"folder": dir.to_string_lossy(), "project": "sinosphere-sans"}).to_string()));
        let t1 = hive.add_task(rid, &json!({"title":"Vector deformer","quote":"use vector deformer cuz you said it's much better","mode":"external","agent":&ext_agent,"project":"sinosphere-sans"}));
        let aid = hive.db.get("select agent_id from tasks where id=?", args!(t1)).unwrap()["agent_id"].as_i64().unwrap();
        let _ = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1"), ("kind", "desktop")], None);
        assert!(hive.active_coordinator(aid).is_some());
        // Record a failure on external runner A before transfer.
        hive.record_evidence(aid, false, "mac_shell", Some("mac_shell: old external failure".into()));
        let ep0 = hive.runner_epoch(aid);

        // 1. Transfer External -> Hive worker: bumps epoch, clears external leases & TurnEvidence, fences ALL external calls!
        let (st_tx, rx) = call(&hive, &tok, "POST", &format!("/api/sessions/{t1}/transfer"), &[], Some(json!({"target": "hive", "resume": true})));
        assert_eq!((st_tx, rx["ok"].as_bool(), rx["role"].as_str()), (200, Some(true), Some("worker")));
        let ep1 = hive.runner_epoch(aid);
        assert!(ep1 > ep0, "transfer_to_hive must bump runner_epoch");
        assert!(hive.active_coordinator(aid).is_none());
        let before_count = hive.db.get("select count(*) as n from tasks where agent_id=?", args!(aid)).unwrap()["n"].as_i64().unwrap();

        // Stale external runner calls targeting this session/task must ALL be fenced (409) BEFORE mutating DB or evidence!
        let (s_req, r_req) = call(&hive, &tok, "POST", "/api/requests", &[], Some(json!({"text":"how can i test this out?","node":"mac","agent":&ext_agent,"context":{"project":"sinosphere-sans"}})));
        let (s_add, r_add) = call(&hive, &tok, "POST", "/api/tasks", &[], Some(json!({"title":"Explain testing","quote":"how can i test this out?","mode":"external","agent":&ext_agent,"project":"sinosphere-sans"})));
        let (s_end, r_end) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/end"), &[], Some(json!({"done":true,"outcome":"Stale external finish"})));
        let (s_prg, r_prg) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/progress"), &[], Some(json!({"who":"agent","text":"Stale progress"})));
        let (s_st, r_st) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/start"), &[], Some(json!({})));
        let (s_vw, r_vw) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/view"), &[], Some(json!({"html":"<div>stale</div>"})));
        let (s_dev, r_dev) = call(&hive, &tok, "POST", "/api/device/call", &[], Some(json!({"tool":"mac_shell","args":{"command":"echo hi","timeout":5},"session":&ext_agent})));
        let (s_apr, r_apr) = call(&hive, &tok, "POST", "/api/approvals", &[], Some(json!({"session":sid,"tool":"shell","action":"destructive_shell","summary":"rm","detail":"rm -rf /tmp/x"})));
        for (lbl, st, body) in [("requests", s_req, r_req), ("tasks", s_add, r_add), ("end", s_end, r_end), ("progress", s_prg, r_prg), ("start", s_st, r_st), ("view", s_vw, r_vw), ("device", s_dev, r_dev), ("approvals", s_apr, r_apr)] {
            assert_eq!(st, 409, "stale external {lbl} must be fenced with 409, got {st}: {body}");
            assert!(s(&body["error"]).contains("Fenced stale external runner"), "{lbl} error must explain fencing: {body}");
        }
        assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=?", args!(aid)).unwrap()["n"].as_i64(), Some(before_count), "fenced add_tasks must insert zero rows");
        assert_eq!(s(&hive.db.get("select role from agents where id=?", args!(aid)).unwrap()["role"]), "worker", "fenced external calls must never hijack agents.role back to external");

        // /api/inbox, GET /api/tasks?session=...&open=1, external_idle, and try_resume_external_cli_detail must also fence transferred sessions.
        let (s_inb, r_inb) = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1")], None);
        assert_eq!((s_inb, r_inb["coordinator_conflict"].as_bool(), r_inb["ownership_transferred"].as_bool(), r_inb["active_coordinator"].as_str(), r_inb["tasks"].as_array().map(Vec::len)), (200, Some(true), Some(true), Some("hive:worker"), Some(0)));
        let (s_open, r_open) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("open", "1")], None);
        let (s_ext, r_ext) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("external", "1")], None);
        let (s_all, r_all) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid)], None);
        assert_eq!((s_open, r_open.as_array().map(Vec::len), s_ext, r_ext.as_array().map(Vec::len), s_all, r_all.as_array().map(Vec::len)), (200, Some(0), 200, Some(0), 200, Some(1)));
        assert!(hive.db.get("select 1 from log where agent_id=? and who='hive' and text like '%external runners fenced%'", args!(aid)).is_some(), "transfer_to_hive must log that external runners are fenced");
        assert!(hive.active_coordinator(aid).is_none(), "fenced /api/inbox must never acquire an external lease");
        hive.external_idle(aid);
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t1)).unwrap()["status"]), "working", "stale external_idle must never flip Hive worker task to idle");
        let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: stale',0)", args!(now(), aid, t1));
        assert_eq!(hive.try_resume_external_cli_detail(&ext_agent, t1, mid, "From owner: stale"), Err("transferred"));

        // 2. Native worker MCP token registered for epoch `ep1` works while owned by Hive, and is fenced after transfer_to_external!
        let mcp_tok = "native-worker-tok-ep1";
        hive.mcp.lock().unwrap().insert(mcp_tok.into(), (aid, ep1));
        let (sm_ok, _) = call(&hive, &tok, "POST", &format!("/mcp/{mcp_tok}"), &[], Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})));
        assert_eq!(sm_ok, 200, "current-epoch native worker MCP token must work");
        hive.record_evidence(aid, false, "mac_shell", Some("mac_shell: native worker fail".into()));

        // Transfer Worker -> External: bumps epoch, clears TurnEvidence, fences stale native worker MCP token!
        let (st_ex, rex) = call(&hive, &tok, "POST", &format!("/api/sessions/{t1}/transfer"), &[], Some(json!({"target": "external", "harness": "antigravity"})));
        assert_eq!((st_ex, rex["ok"].as_bool(), rex["role"].as_str()), (200, Some(true), Some("external")));
        let ep2 = hive.runner_epoch(aid);
        assert!(ep2 > ep1, "transfer_to_external must bump runner_epoch");
        let (sm_fenced, rm_fenced) = call(&hive, &tok, "POST", &format!("/mcp/{mcp_tok}"), &[], Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_tasks","arguments":{"title":"Zombie task","estimated_mins":5}}})));
        assert_eq!(sm_fenced, 409, "stale native worker MCP token must be fenced with 409: {rm_fenced}");
        assert!(s(&rm_fenced["error"]).contains("Fenced stale Hive worker"), "got: {rm_fenced}");
        // Late evidence from superseded native epoch must never bleed into external runner!
        hive.record_evidence_for_epoch(aid, ep1, false, "mac_shell", Some("late zombie fail".into()));
        // External runner now owns the session cleanly and can see open tasks & close its task without cross-runner failure bleed!
        let (s_open_back, r_open_back) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("open", "1")], None);
        assert_eq!((s_open_back, r_open_back.as_array().map(Vec::len)), (200, Some(1)), "after transfer back to external, GET /api/tasks?open=1 must return open tasks again");
        let (s_end_ok, r_end_ok) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/end"), &[], Some(json!({"done":true,"outcome":"Verified cleanly after transfer back to external."})));
        assert_eq!(s_end_ok, 200, "external end_tasks must succeed without native failure bleed: {r_end_ok}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn transfer_to_hive_sets_vm_target_and_cascades_to_all_non_done_subagents() {
        let (hive, tok, dir) = mk("cascade-cloud");
        let ts = now();
        let sid = "aa11bb22-3344-4555-8666-77889900aabb";
        let ext_agent = format!("antigravity:{sid}");
        let req_id = hive.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac',?,'Ship project',?,'external','')",
            args!(ts, &ext_agent, json!({"folder": "/Users/you/nonexistent-mac-only-repo", "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
        );
        let parent_tid = hive.add_task(req_id, &json!({"title":"Parent Lead","quote":"Ship project","mode":"external","agent":&ext_agent,"project":"cloud-proj","nodes":["mac"]}));
        let parent_aid = hive.db.get("select agent_id from tasks where id=?", args!(parent_tid)).unwrap()["agent_id"].as_i64().unwrap();

        // Child 1: active Hive subagent running on Mac.
        let c1_rid = hive.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Subagent 1',?,'direct','')",
            args!(ts, json!({"parent_task_id": parent_tid, "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
        );
        let c1_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub 1','working',?,?)", args!(ts, ts));
        let c1_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'cloud-proj','Sub 1','Sub 1','[\"mac\"]','normal','working',?,'direct',?,?)", args!(c1_rid, c1_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(c1_tid, c1_aid));

        // Child 2: somehow external child subagent -> must convert to role='subagent' / mode='direct' + VM target!
        let c2_rid = hive.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','antigravity:child-ext-9999','Subagent 2',?,'external','')",
            args!(ts, json!({"parent_task_id": parent_tid, "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
        );
        let c2_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:child-ext-9999','working',?,?)", args!(ts, ts));
        let c2_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'cloud-proj','Sub 2','Sub 2','[\"mac\"]','normal','working',?,'external',?,?)", args!(c2_rid, c2_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(c2_tid, c2_aid));

        // Child 3: already done subagent -> must NOT be moved.
        let c3_rid = hive.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Done sub',?,'direct','')",
            args!(ts, json!({"parent_task_id": parent_tid, "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
        );
        let c3_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'cloud-proj','Done Sub','Done Sub','[\"mac\"]','normal','done',0,'direct',?,?)", args!(c3_rid, ts, ts));

        let (st, resp) = call(&hive, &tok, "POST", &format!("/api/sessions/{parent_tid}/transfer"), &[], Some(json!({"target": "hive"})));
        assert_eq!(st, 200);
        assert_eq!(resp["subagents_moved"].as_i64(), Some(2), "got: {resp}");
        assert!(s(&resp["message"]).contains("and 2 subagent(s) moved to Cloud"), "got: {resp}");

        let ctx_of = |rid: i64| serde_json::from_str::<Value>(&s(&hive.db.get("select context from requests where id=?", args!(rid)).unwrap()["context"])).unwrap();
        let (p_ctx, c1_ctx, c2_ctx, c3_ctx) = (ctx_of(req_id), ctx_of(c1_rid), ctx_of(c2_rid), ctx_of(c3_rid));
        assert_eq!((p_ctx["execution_target"].as_str(), p_ctx["edit_on_device"].as_str()), (Some("vm"), Some("")));
        assert_eq!((c1_ctx["execution_target"].as_str(), c1_ctx["edit_on_device"].as_str(), c1_ctx["transferred_to"].as_str()), (Some("vm"), Some(""), Some("hive")));
        assert_eq!((c2_ctx["execution_target"].as_str(), c2_ctx["edit_on_device"].as_str(), c2_ctx["transferred_to"].as_str()), (Some("vm"), Some(""), Some("hive")));
        assert_eq!(c3_ctx["execution_target"].as_str(), Some("mac"), "done child subagent must stay untouched");

        assert!(crate::hive::list(&hive.db.get("select nodes from tasks where id=?", args!(c1_tid)).unwrap()["nodes"]).iter().any(|n| n == "vm"));
        let c2_task = hive.db.get("select mode, nodes from tasks where id=?", args!(c2_tid)).unwrap();
        let c2_ag = hive.db.get("select role, kind from agents where id=?", args!(c2_aid)).unwrap();
        assert_eq!((s(&c2_task["mode"]).as_str(), s(&c2_ag["role"]).as_str()), ("direct", "subagent"));
        assert_ne!(s(&c2_ag["kind"]), "claude");
        assert!(crate::hive::list(&c2_task["nodes"]).iter().any(|n| n == "vm"));
        assert!(hive.db.get("select 1 from log where task_id=? and who='hive' and text like '%Cloud VM%'", args!(c1_tid)).is_some());
        assert!(hive.db.get("select 1 from log where task_id=? and who='hive' and text like '%Cloud VM%'", args!(c2_tid)).is_some());
        assert!(parent_aid > 0 && c3_tid > 0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn transfer_to_hive_updates_project_vm_node_clears_external_wake_state_and_fences_open_tasks() {
        let (hive, tok, dir) = mk("demo-tx");
        let ts = now();
        let sid = "bb22cc33-4455-4666-8777-889900aabbcc";
        let ext_agent = format!("antigravity:{sid}");
        hive.db.run(
            "insert into projects(slug,title,summary,path,node,default_nodes,updated) values('demo-app','Demo App','','/Users/you/demo-app','mac','[\"mac\"]',?)",
            args!(ts),
        );
        let req_id = hive.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac',?,'Ship demo app',?,'external','')",
            args!(ts, &ext_agent, json!({"folder": "/Users/you/demo-app", "project": "demo-app", "execution_target": "mac"}).to_string()),
        );
        let tid = hive.add_task(req_id, &json!({"title":"Demo app feature","quote":"Ship demo app","mode":"external","agent":&ext_agent,"project":"demo-app","nodes":["mac"]}));
        let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
        // Seed pending external wake state: inflight wake, last_cli_wake_msgs, ext_sweep cooldown, unseen inbox msg, and stale delivery error.
        hive.external_wake_inflight.lock().unwrap().insert(aid);
        hive.last_cli_wake_msgs.lock().unwrap().insert(aid, (ts, vec![999]));
        hive.sent_ids.lock().unwrap().insert(format!("ext_sweep:{aid}"), (std::time::Instant::now(), json!(999)));
        let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: keep going',0)", args!(ts, aid, tid));
        hive.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', why='Saved your reply in Hive, but Mac was offline', need='Deliver now' where id=?", args!(tid));

        let (st, resp) = call(&hive, &tok, "POST", &format!("/api/sessions/{tid}/transfer"), &[], Some(json!({"target": "hive"})));
        assert_eq!((st, resp["ok"].as_bool()), (200, Some(true)));
        let proj = hive.db.get("select node, default_nodes from projects where slug='demo-app'", &[]).unwrap();
        assert_eq!((s(&proj["node"]).as_str(), s(&proj["default_nodes"]).as_str()), ("vm", "[\"vm\"]"));
        assert!(!hive.external_wake_inflight.lock().unwrap().contains(&aid));
        assert!(!hive.last_cli_wake_msgs.lock().unwrap().contains_key(&aid));
        assert!(!hive.sent_ids.lock().unwrap().contains_key(&format!("ext_sweep:{aid}")));
        assert_eq!(hive.db.get("select seen from messages where id=?", args!(mid)).unwrap()["seen"].as_i64(), Some(1));
        assert!(hive.db.get("select 1 from log where agent_id=? and who='hive' and text like '%external runners fenced%'", args!(aid)).is_some());
        // Fenced external queries must see empty open tasks and ownership_transferred=true on inbox.
        let (st_open, open_rows) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("open", "1")], None);
        let (st_inb, inb) = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1"), ("peek", "1")], None);
        assert_eq!((st_open, open_rows.as_array().map(Vec::len), st_inb, inb["ownership_transferred"].as_bool(), inb["tasks"].as_array().map(Vec::len)), (200, Some(0), 200, Some(true), Some(0)));
        // When Mac is offline and no VM checkout exists yet, Transfer to Cloud must return an explicit mac_offline warning.
        assert_eq!(resp["workspace_sync"]["status"].as_str(), Some("mac_offline"));
        assert!(!resp["warnings"].as_array().unwrap().is_empty());

        // Once the VM checkout exists at state/work/demo-app, handing off to Cloud VM rebinds folder & projects.path (saving local_folder), and switching back to Mac restores local_folder.
        let vm_checkout = hive.project_dir("demo-app").unwrap();
        std::fs::create_dir_all(&vm_checkout).unwrap();
        let (st_h, h_vm) = call(&hive, &tok, "POST", &format!("/api/tasks/{tid}/handoff-node"), &[], Some(json!({"target": "vm"})));
        assert_eq!((st_h, h_vm["ok"].as_bool()), (200, Some(true)));
        assert_eq!(h_vm["folder"].as_str(), Some(vm_checkout.to_string_lossy().as_ref()));
        let ctx_vm: Value = serde_json::from_str(&s(&hive.db.get("select context from requests where id=?", args!(req_id)).unwrap()["context"])).unwrap();
        assert_eq!((ctx_vm["folder"].as_str(), ctx_vm["local_folder"].as_str()), (Some(vm_checkout.to_string_lossy().as_ref()), Some("/Users/you/demo-app")));
        assert_eq!(s(&hive.db.get("select path from projects where slug='demo-app'", &[]).unwrap()["path"]), vm_checkout.to_string_lossy());
        let (st_m, _) = call(&hive, &tok, "POST", &format!("/api/tasks/{tid}/handoff-node"), &[], Some(json!({"target": "mac"})));
        assert_eq!(st_m, 200);
        let ctx_mac: Value = serde_json::from_str(&s(&hive.db.get("select context from requests where id=?", args!(req_id)).unwrap()["context"])).unwrap();
        assert_eq!(ctx_mac["folder"].as_str(), Some("/Users/you/demo-app"));
        assert_eq!(s(&hive.db.get("select path from projects where slug='demo-app'", &[]).unwrap()["path"]), "/Users/you/demo-app");
        std::fs::remove_dir_all(dir).ok();
    }
}
