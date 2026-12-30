//! External CLI session resume command builders and local/Mac wake dispatch.
use super::{node_online, resolve_agy_model, session_leases, strip_effort_suffix, Hive};
use crate::{args, db::now};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

impl Hive {
    pub(crate) fn shell_quote(raw: &str) -> String { format!("'{}'", raw.replace('\'', "'\\''")) }

    pub(crate) fn remote_cli_resume_cmd(cli: &str, args_vec: &[String], cwd: &str) -> String {
        let cmd = std::iter::once(cli).chain(args_vec.iter().map(String::as_str)).map(Self::shell_quote).collect::<Vec<_>>().join(" ");
        let bg = format!("(PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\" nohup {cmd} </dev/null >/dev/null 2>&1 &)");
        if cwd.trim().is_empty() { bg } else { format!("cd {} && {bg}", Self::shell_quote(cwd.trim())) }
    }

    pub(crate) fn parse_cli_thread_marker(out: &str) -> Option<String> {
        out.lines().find_map(|l| {
            let v = l.trim().strip_prefix("HIVE_CLI_THREAD:")?.trim();
            (!v.is_empty() && v.len() <= 96 && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))).then(|| v.to_string())
        })
    }

    pub(crate) fn build_agy_continuity_prompt(&self, agent_id: i64, sid: &str, folder: &str, msgs: &[String]) -> String { session_leases::continuity_prompt(self, agent_id, sid, folder, msgs) }

    pub(crate) fn parse_agy_wake_result(exit_ok: bool, out: &str) -> Result<Option<String>, &'static str> {
        if out.contains("HIVE_WAKE_BUSY") || out.contains("HIVE_BUSY") { Err("busy") }
        else if out.contains("HIVE_ERR:AGY_NOT_SIGNED_IN") || out.trim_start().starts_with("exit 126") { Err("agy_not_signed_in") }
        else if out.contains("HIVE_ERR:CLI_MISSING") || out.trim_start().starts_with("exit 127") { Err("cli_missing") }
        else if !exit_ok { Err("failed") }
        else if let Some(cid) = Self::parse_cli_thread_marker(out) { Ok(Some(cid)) }
        else if out.contains("HIVE_CLI_DELIVERED") { Ok(None) } else { Err("failed") }
    }

    pub fn cli_resume_args(agent_name: &str, msg: &str) -> Option<(&'static str, Vec<String>)> {
        let (prefix, sid) = agent_name.split_once(':')?; let sid = sid.trim();
        if sid.is_empty() || sid.chars().any(char::is_whitespace) || sid.starts_with('-') { return None; }
        match prefix {
            "claude" => Some(("claude", vec!["--resume".into(), sid.into(), "-p".into(), msg.into()])),
            "codex" => Some(("codex", vec!["exec".into(), "resume".into(), sid.into(), msg.into()])),
            "antigravity" => Some(("agy", vec!["--conversation".into(), sid.into(), "--print".into(), msg.into()])),
            _ => None,
        }
    }

    pub(crate) fn agy_cli_signed_in(bin: &Path) -> bool { Command::new(bin).args(["login", "--status"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) }

    pub(crate) fn run_local_cli_resume(bin: &Path, args_vec: &[String], cwd: &Path) -> bool {
        if bin.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == "agy" || n.eq_ignore_ascii_case("agy.exe")) && !Self::agy_cli_signed_in(bin) { return false; }
        let Ok(mut child) = Command::new(bin).args(args_vec).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false; };
        for _ in 0..5 { std::thread::sleep(Duration::from_millis(50)); match child.try_wait() { Ok(Some(st)) => return st.success(), Ok(None) => {}, Err(_) => return false } }
        true
    }

    #[cfg(test)]
    pub(crate) fn try_resume_external_cli(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str) -> bool { self.try_resume_external_cli_detail(agent_name, task_id, msg_id, msg).is_ok() }

    pub(crate) fn remote_agy_wake_cmd(sid: &str, saved_thread: &str, model: &str, cwd: &str, direct_msg: &str, seed_prompt: &str) -> String {
        let cd = if cwd.trim().is_empty() { String::new() } else { format!("if [ -d {c} ]; then cd {c}; fi; ", c = Self::shell_quote(cwd.trim())) };
        let py_tail = "import json,os,sys; p=sys.argv[1]; f=open(p,'rb'); sz=os.path.getsize(p); (f.seek(sz-40960),f.readline()) if sz>40960 else None; rows=[( 'Owner' if v.get('type')=='USER_INPUT' else 'Agent', (v.get('content') or v.get('text') or '').strip()[:420]) for raw in f for v in [json.loads(raw)] if v.get('type') in ('USER_INPUT','PLANNER_RESPONSE') and (v.get('content') or v.get('text') or '').strip()]; print('\\nRecent Antigravity Desktop context (tail):\\n'+'\\n'.join(f'- {w}: {c}' for w,c in rows[-6:])) if rows else None";
        let py_dirty = "import json,os,sys,time; p=os.path.expanduser(sys.argv[1]); d={}\ntry: d=json.load(open(p))\nexcept Exception: pass\nnow=int(time.time()*1000)\nfor s in sys.argv[2:]:\n if s: d[s]=max(now,int(d.get(s,0))+1)\ntmp=p+'.tmp'; open(tmp,'w').write(json.dumps(d)); os.replace(tmp,p)";
        let py_live = "import os,sys,time; now=time.time(); sys.exit(0 if any(p and os.path.isfile(p) and (now-os.path.getmtime(p))<=60 for p in sys.argv[1:]) else 1)";
        format!(
            concat!(
                "PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"; command -v agy >/dev/null 2>&1 || {{ echo HIVE_ERR:CLI_MISSING; exit 1; }}; agy login --status >/dev/null 2>&1 || {{ echo HIVE_ERR:AGY_NOT_SIGNED_IN; exit 1; }}; {cd}",
                "SID={sid}; SAVED={saved}; MDL={mdl}; DIRTY=\"$HOME/.config/hive/inbox-dirty.json\"; PIDF=\"$HOME/.config/hive/agy-wake-$SID.pid\"; DB=\"$HOME/.gemini/antigravity/conversation_summaries.db\"; mkdir -p \"$HOME/.config/hive\" 2>/dev/null || true; ",
                "mark_dirty() {{ command -v python3 >/dev/null 2>&1 && python3 -c {pdirty} \"$DIRTY\" \"$SID\" \"$SAVED\" 2>/dev/null || true; }}; ",
                "if [ -f \"$PIDF\" ]; then opid=$(cat \"$PIDF\" 2>/dev/null); if [ -n \"$opid\" ] && kill -0 \"$opid\" 2>/dev/null; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi; rm -f \"$PIDF\"; fi; ",
                "WPIDF=\"$HOME/.config/hive/wait-inbox-$SID.pid\"; SWPIDF=\"\"; [ -n \"$SAVED\" ] && SWPIDF=\"$HOME/.config/hive/wait-inbox-$SAVED.pid\"; ",
                "for wf in \"$WPIDF\" \"$SWPIDF\"; do if [ -n \"$wf\" ] && [ -f \"$wf\" ]; then wpid=$(cat \"$wf\" 2>/dev/null); if [ -n \"$wpid\" ] && kill -0 \"$wpid\" 2>/dev/null; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi; rm -f \"$wf\"; fi; done; ",
                "TF=\"$HOME/.gemini/antigravity/brain/$SID/.system_generated/logs/transcript.jsonl\"; CTF=\"\"; [ -n \"$SAVED\" ] && CTF=\"$HOME/.gemini/antigravity-cli/brain/$SAVED/.system_generated/logs/transcript.jsonl\"; ",
                "if {{ [ -f \"$TF\" ] || {{ [ -n \"$CTF\" ] && [ -f \"$CTF\" ]; }}; }} && command -v python3 >/dev/null 2>&1 && python3 -c {plive} \"$TF\" \"$CTF\" 2>/dev/null; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi; ",
                "if [ -f \"$DB\" ] && command -v sqlite3 >/dev/null 2>&1 && pgrep -x Antigravity >/dev/null 2>&1; then case \"$SID\" in *[!A-Za-z0-9_-]*) ;; *) st=$(sqlite3 -init /dev/null -batch -noheader -readonly \"$DB\" \"select status from conversation_summaries where conversation_id='$SID' and killed=0 limit 1;\" 2>/dev/null || true); if [ \"$st\" = \"CASCADE_RUN_STATUS_RUNNING\" ]; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi ;; esac; fi; ",
                "PF=$(mktemp /tmp/hive-agy-p.XXXXXX); LOG=$(mktemp /tmp/hive-agy-l.XXXXXX); ",
                "if [ -d \"$HOME/.gemini/antigravity-cli/brain/$SID\" ]; then TGT=\"$SID\"; printf '%s' {dmsg} >\"$PF\"; elif [ -n \"$SAVED\" ] && [ -d \"$HOME/.gemini/antigravity-cli/brain/$SAVED\" ]; then TGT=\"$SAVED\"; printf '%s' {dmsg} >\"$PF\"; else CL=$(agy conversations list --limit 0 2>/dev/null || true); if printf '%s' \"$CL\" | grep -Fq \"$SID\"; then TGT=\"$SID\"; printf '%s' {dmsg} >\"$PF\"; elif [ -n \"$SAVED\" ] && printf '%s' \"$CL\" | grep -Fq \"$SAVED\"; then TGT=\"$SAVED\"; printf '%s' {dmsg} >\"$PF\"; else TGT=\"\"; printf '%s' {seed} >\"$PF\"; [ -f \"$TF\" ] && command -v python3 >/dev/null 2>&1 && python3 -c {py} \"$TF\" >>\"$PF\" 2>/dev/null || true; fi; fi; ",
                "launch() {{ M=\"$1\"; P=\"$(cat \"$PF\")\"; set -- --output-format stream-json --dangerously-skip-permissions --disable-slash-commands; [ -n \"$M\" ] && set -- \"$@\" --model \"$M\"; [ -n \"$TGT\" ] && set -- \"$@\" --conversation \"$TGT\"; HIVE_SESSION_OVERRIDE=\"$SID\" nohup /bin/sh -c 'PF_PID=\"$1\"; PR=\"$2\"; shift 2; agy \"$@\" --print \"$PR\"; rc=$?; rm -f \"$PF_PID\"; exit \"$rc\"' _ \"$PIDF\" \"$P\" \"$@\" </dev/null >\"$LOG\" 2>&1 & pid=$!; printf '%s' \"$pid\" >\"$PIDF\"; }}; ",
                "wait_init() {{ i=0; while [ $i -lt 50 ]; do cid=$(grep -oE '\"conversation_id\":\"[A-Za-z0-9_-]+\"' \"$LOG\" 2>/dev/null | head -1 | cut -d'\"' -f4); if [ -n \"$cid\" ]; then echo \"HIVE_CLI_THREAD:$cid\"; rm -f \"$PF\" \"$LOG\"; exit 0; fi; case \"$(ps -o stat= -p \"$pid\" 2>/dev/null)\" in \"\"|Z*) wait \"$pid\"; wrc=$?; cid=$(grep -oE '\"conversation_id\":\"[A-Za-z0-9_-]+\"' \"$LOG\" 2>/dev/null | head -1 | cut -d'\"' -f4); if [ -n \"$cid\" ]; then echo \"HIVE_CLI_THREAD:$cid\"; rm -f \"$PF\" \"$LOG\"; exit 0; fi; if [ \"$wrc\" -eq 0 ]; then echo HIVE_CLI_DELIVERED; rm -f \"$PF\" \"$LOG\"; exit 0; fi; return $wrc ;; esac; sleep 0.2; i=$((i+1)); done; if kill -0 \"$pid\" 2>/dev/null; then echo HIVE_CLI_DELIVERED; rm -f \"$PF\" \"$LOG\"; exit 0; fi; return 1; }}; ",
                "launch \"$MDL\"; wait_init; rc=$?; if [ $rc -ne 0 ] && [ -n \"$MDL\" ] && grep -qi 'model' \"$LOG\" 2>/dev/null; then : >\"$LOG\"; launch \"\"; wait_init; rc=$?; fi; tail -c 600 \"$LOG\" 2>/dev/null || true; rm -f \"$PF\" \"$LOG\"; exit \"${{rc:-1}}\""
            ),
            cd = cd, sid = Self::shell_quote(sid), saved = Self::shell_quote(saved_thread), mdl = Self::shell_quote(model), dmsg = Self::shell_quote(direct_msg), seed = Self::shell_quote(seed_prompt), py = Self::shell_quote(py_tail), pdirty = Self::shell_quote(py_dirty), plive = Self::shell_quote(py_live),
        )
    }

    fn external_agy_model(&self, agent_row: &Option<Value>) -> String {
        let Some(a) = agent_row else { return String::new(); };
        let (m, e) = (s(&a["model"]), s(&a["effort"]));
        let (m, e) = (m.trim(), e.trim());
        if m.is_empty() || m.chars().any(char::is_whitespace) { return String::new(); }
        let fam = strip_effort_suffix(m);
        resolve_agy_model(&self.raw_provider_models("antigravity"), fam, e).unwrap_or_else(|| {
            if !e.is_empty() && !m.to_ascii_lowercase().ends_with(&format!("-{}", e.to_ascii_lowercase())) { format!("{fam}-{}", e.to_ascii_lowercase()) } else { m.to_string() }
        })
    }

    pub(crate) fn try_resume_external_cli_detail(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str) -> Result<(), &'static str> {
        struct WakeInflightGuard<'a>(&'a Mutex<HashSet<i64>>, i64);
        impl Drop for WakeInflightGuard<'_> { fn drop(&mut self) { if self.1 > 0 { self.0.lock().unwrap().remove(&self.1); } } }
        if self.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) { return Err("already_seen"); }
        let Some((cli, args_vec)) = Self::cli_resume_args(agent_name, msg) else { return Err("unsupported"); };
        if !matches!(cli, "claude" | "codex" | "agy") { return Err("unsupported"); }
        let sid = agent_name.split_once(':').map(|(_, id)| id.trim()).unwrap_or("");
        let mut folder = self.db.get("select r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).and_then(|c| c["folder"].as_str().map(String::from)).unwrap_or_default();
        if folder.trim().is_empty() { folder = self.db.get("select p.path from tasks t join projects p on lower(p.slug)=lower(t.project) where t.id=?", args!(task_id)).map(|r| s(&r["path"])).unwrap_or_default(); }
        let agent_row = self.db.get("select a.id, coalesce(a.role,'') as role, coalesce(a.kind,'') as kind, coalesce(a.thread,'') as thread, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort from tasks t join agents a on a.id=t.agent_id where t.id=?", args!(task_id))
            .or_else(|| { let (raw, bare) = crate::ops::session_args(agent_name); self.db.get(&format!("select a.id, coalesce(a.role,'') as role, coalesce(a.kind,'') as kind, coalesce(a.thread,'') as thread, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort from agents a where coalesce(a.role,'')!='subagent' and {} order by case when a.role='external' or a.kind='claude' then 0 else 1 end, a.id desc limit 1", crate::ops::SESSION_NAME_SQL), args!(raw, bare)) });
        let (aid, saved_thread) = (agent_row.as_ref().and_then(|r| r["id"].as_i64()).unwrap_or(0), agent_row.as_ref().map(|r| s(&r["thread"])).unwrap_or_default());
        if aid > 0 && (agent_row.as_ref().is_some_and(|r| s(&r["role"]) != "external" && s(&r["kind"]) != "claude") || self.is_worker_running(aid)) {
            return Err("transferred");
        }
        let _inflight = if aid > 0 {
            if !self.external_wake_inflight.lock().unwrap().insert(aid) { return Err("busy"); }
            Some(WakeInflightGuard(&self.external_wake_inflight, aid))
        } else { None };
        let primary_active = || aid > 0 && self.active_coordinator(aid).is_some_and(|(_, primary)| primary);
        if cli == "agy" && aid > 0 && (self.is_external_recently_active(aid, 30_000) || primary_active()) { self.mark_mac_inbox_dirty(&[sid, &saved_thread]); return Err("busy"); }
        if self.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) { return Err("already_seen"); }
        let unseen = if aid > 0 { self.db.all("select id, text from messages where to_agent=? and kind='inbox' and seen=0 order by id asc limit 12", args!(aid)) } else { Vec::new() };
        let delivered_ids: Vec<i64> = if unseen.is_empty() { vec![msg_id] } else { unseen.iter().filter_map(|r| r["id"].as_i64()).collect() };
        let combined_msgs: Vec<String> = if unseen.is_empty() { vec![msg.to_string()] } else { unseen.iter().map(|r| s(&r["text"])).filter(|t| !t.trim().is_empty()).collect() };
        let (direct_msg, agy_model) = (combined_msgs.join("\n\n"), if cli == "agy" { self.external_agy_model(&agent_row) } else { String::new() });
        let seed_prompt = if cli == "agy" { self.build_agy_continuity_prompt(aid, sid, &folder, &combined_msgs) } else { String::new() };
        let local_cwd = (!folder.is_empty() && Path::new(&folder).is_dir()).then(|| folder.clone());
        let local_bin = (!Self::test_engine_isolated()).then(|| local_cwd.as_ref().and_then(|_| crate::setup::find_bin(&self.state, if cli == "agy" { "antigravity" } else { cli }))).flatten();
        let mut new_thread: Option<String> = None;
        let res = if let (Some(bin), Some(cwd)) = (local_bin, local_cwd) {
            if cli == "agy" {
                let sh_cmd = Self::remote_agy_wake_cmd(sid, &saved_thread, &agy_model, &cwd, &direct_msg, &seed_prompt);
                match Command::new("/bin/sh").args(["-c", &sh_cmd]).output() {
                    Ok(o) => {
                        let out = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                        Self::parse_agy_wake_result(o.status.success(), &out).map(|thr| { new_thread = thr; })
                    }
                    Err(_) => Err("failed"),
                }
            } else if Self::run_local_cli_resume(&bin, &args_vec, Path::new(&cwd)) { Ok(()) } else { Err("failed") }
        } else if let Some(node) = self.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 4", &[]).into_iter().find(node_online) {
            let sh_cmd = if cli == "agy" { Self::remote_agy_wake_cmd(sid, &saved_thread, &agy_model, &folder, &direct_msg, &seed_prompt) } else {
                let base = Self::remote_cli_resume_cmd(cli, &args_vec, &folder);
                let checked = base.strip_suffix("2>&1 &)").map_or(base.clone(), |p| format!("{p}2>&1 & pid=$!; i=0; while [ $i -lt 25 ]; do sleep 0.1; case \"$(ps -o stat= -p \"$pid\" 2>/dev/null)\" in \"\"|Z*) wait \"$pid\"; exit $? ;; esac; i=$((i+1)); done; exit 0)"));
                format!("PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"; command -v {} >/dev/null 2>&1 || {{ echo HIVE_ERR:CLI_MISSING; exit 1; }}; {checked}", Self::shell_quote(cli))
            };
            match self.call_node(&node, "mac_shell", &json!({"command": sh_cmd, "timeout": 22}), 0, 28) {
                Ok(v) if v["error"].is_null() => {
                    let out = s(&v["text"]);
                    let ok0 = out.trim_start().starts_with("exit 0");
                    if cli == "agy" { Self::parse_agy_wake_result(ok0, &out).map(|thr| { new_thread = thr; }) }
                    else if ok0 { Ok(()) }
                    else if out.contains("HIVE_ERR:CLI_MISSING") || out.trim_start().starts_with("exit 127") { Err("cli_missing") }
                    else { Err("failed") }
                }
                _ => Err("failed"),
            }
        } else { Err("offline") };
        if res.is_ok() {
            if aid > 0 && (self.is_hive_managed_worker(aid) || self.is_worker_running(aid)) { return Err("transferred"); }
            if cli == "agy" && primary_active() { self.mark_mac_inbox_dirty(&[sid, &saved_thread]); return Err("busy"); }
            let ts = now();
            if aid > 0 { if let Some(thr) = new_thread.filter(|t| !t.is_empty() && t != sid) { self.db.run("update agents set thread=?, status='working', updated=? where id=?", args!(thr, ts, aid)); } }
            for mid in &delivered_ids { self.db.run("update messages set seen=1 where id=? and seen=0", args!(*mid)); }
            if cli == "agy" && aid > 0 && !delivered_ids.is_empty() {
                let mut g = self.last_cli_wake_msgs.lock().unwrap();
                if g.len() > 256 { g.retain(|_, (at, _)| ts.saturating_sub(*at) <= 120_000); }
                g.insert(aid, (ts, delivered_ids));
            }
            self.bump();
        }
        res
    }
}
