//! Engine/provider resolution, worker model/effort selection, and workspace CWD helpers.
use super::{
    agy_effort, agy_needs_effort_flag, automatic_model, list, model_routing, normalize_effort,
    resolve_agy_model, strip_effort_suffix, Engine, Hive, AGY_AGENT, AGY_PLANNER, CLAUDE_AGENT,
    CLAUDE_PLANNER, EFFORT_ORDER, PLANNER_MODEL,
};
use crate::{args, db::now};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::path::{Path, PathBuf};

impl Hive {
    pub fn planning_folders(&self) -> Vec<String> {
        self.db
            .all(
                "select distinct coalesce(json_extract(context,'$.folder'),'') as folder from requests where status in ('new','planning') and coalesce(agent,'')='' and node not like 'monitor:#%' and node not like 'worker:#%'",
                &[],
            )
            .into_iter()
            .map(|r| s(&r["folder"]))
            .collect()
    }

    pub fn is_planning(&self) -> bool {
        !self.planning_folders().is_empty()
    }

    pub fn engine_name(&self) -> &'static str {
        Self::engine_id(&self.engine)
    }
    pub(crate) fn engine_id(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => "claude",
            Engine::Antigravity { .. } => "antigravity",
            Engine::Codex { .. } => "codex",
        }
    }
    pub(crate) fn worker_kind_for(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => CLAUDE_AGENT,
            Engine::Antigravity { .. } => AGY_AGENT,
            Engine::Codex { .. } => "codex",
        }
    }
    pub fn default_for_engine(e: &Engine) -> (&'static str, &'static str) {
        match e {
            Engine::Claude { .. } => CLAUDE_PLANNER,
            Engine::Antigravity { .. } => AGY_PLANNER,
            Engine::Codex { .. } => PLANNER_MODEL,
        }
    }
    pub(crate) fn mk_engine(state: &Path, id: &str, bin: &Path) -> Engine {
        let (cmd, env) = (bin.to_string_lossy().into(), crate::setup::engine_env(state, id));
        match id {
            "claude" => Engine::Claude { cmd, env },
            "antigravity" => Engine::Antigravity { cmd, env },
            _ => Engine::Codex { cmd, env },
        }
    }
    pub(crate) fn resolve_worker_selection(&self, eng: &Engine, raw_model: &str, raw_effort: &str) -> Result<(String, String), String> {
        let (_, def_e) = Self::default_for_engine(eng);
        let (prov, raw) = (Self::engine_id(eng), raw_model.trim());
        let inline_eff = if matches!(raw_effort.trim(), "" | "default") { model_routing::extract_inline_effort(raw) } else { None };
        let mut effort = normalize_effort(eng, inline_eff.unwrap_or(raw_effort), def_e);
        let catalog = self.raw_provider_models(prov);
        let model = if raw.is_empty() {
            let selection = automatic_model(prov, &catalog, &effort)?;
            if prov == "antigravity" { return Ok(selection); }
            selection.0
        } else {
            model_routing::match_catalog_model(prov, &catalog, raw, &effort).unwrap_or_else(|| raw.to_owned())
        };
        if prov == "antigravity" && matches!(raw_effort.trim(), "" | "default") && !agy_needs_effort_flag(&model) {
            let actual = agy_effort(&model, &effort);
            return Ok((model, actual));
        }
        let allowed = self.efforts_for(prov, &model);
        if !allowed.is_empty() && !allowed.iter().any(|x| x == &effort) {
            let want = EFFORT_ORDER.iter().position(|&k| k == effort.as_str()).unwrap_or(3);
            effort = allowed.iter().min_by_key(|a| EFFORT_ORDER.iter().position(|&k| k == a.as_str()).unwrap_or(3).abs_diff(want)).cloned().unwrap_or(effort);
        }
        if matches!(eng, Engine::Antigravity { .. }) {
            let resolved = model_routing::match_catalog_model(prov, &catalog, &model, &effort)
                .or_else(|| resolve_agy_model(&catalog, strip_effort_suffix(&model), &effort))
                .unwrap_or(model);
            let actual = agy_effort(&resolved, &effort);
            return Ok((resolved, actual));
        }
        Ok((model, effort))
    }
    pub(crate) fn fallback_provider(&self, exclude: &str) -> Option<&'static str> { self.fallback_provider_with(exclude, Self::test_engine_isolated()) }
    fn fallback_provider_with(&self, exclude: &str, isolated: bool) -> Option<&'static str> {
        if self.is_stub() || isolated { return None; }
        let skip = crate::setup::normalize_engine(exclude).unwrap_or(exclude);
        let def = crate::setup::engine(&self.state);
        let mut order = Vec::with_capacity(4);
        if let Some(d) = crate::setup::normalize_engine(&def) { order.push(d); }
        for p in ["antigravity", "claude", "codex"] { if !order.contains(&p) { order.push(p); } }
        order.into_iter().find(|&p| p != skip && crate::setup::find_bin(&self.state, p).is_some() && crate::setup::probe_account(&self.state, p).1)
    }
    pub fn resolve_engine(&self, requested: &str) -> Result<Engine, String> { self.resolve_engine_with(requested, Self::test_engine_isolated()) }
    fn resolve_engine_with(&self, requested: &str, isolated: bool) -> Result<Engine, String> {
        let req = requested.trim();
        let target = if req.is_empty() || req.eq_ignore_ascii_case("auto") {
            if !isolated && self.state.join("engine").is_file() {
                let def = crate::setup::engine(&self.state);
                if def != self.engine_name() {
                    if let Some(bin) = crate::setup::find_bin(&self.state, &def) {
                        if crate::setup::probe_account_swr(&self.state, &def).1 {
                            return Ok(Self::mk_engine(&self.state, &def, &bin));
                        }
                    }
                }
            }
            return Ok(self.engine.clone());
        } else {
            crate::setup::normalize_engine(req)
                .ok_or_else(|| format!("Unknown AI provider '{req}' (use codex|claude|antigravity)."))?
        };
        if isolated {
            if target == self.engine_name() { return Ok(self.engine.clone()); }
            let strict = std::env::var_os("HIVE_TEST_ISOLATE_ENGINE").is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"));
            let local_bin = crate::setup::exe(&self.state.join("bin"), if target == "antigravity" { "agy" } else { target });
            if !strict && local_bin.is_file() { return Ok(Self::mk_engine(&self.state, target, &local_bin)); }
            return Err("real system CLI disabled in test mode".into());
        }
        let use_self = matches!(&self.engine, Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } if cmd.is_empty());
        if target == self.engine_name() && use_self { return Ok(self.engine.clone()); }
        let bin = crate::setup::find_bin(&self.state, target)
            .ok_or_else(|| format!("{} is not installed on this Hive Server.", crate::setup::label(target)))?;
        if !crate::setup::probe_account_swr(&self.state, target).1 {
            return Err(format!(
                "{} is not signed in on this Hive Server. Open Accounts to sign in on the server.",
                crate::setup::label(target)
            ));
        }
        Ok(Self::mk_engine(&self.state, target, &bin))
    }

    pub(crate) fn norm_hash(text: &str) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in text.bytes().filter(|b| b.is_ascii_alphanumeric()).map(|b| b.to_ascii_lowercase()) { h = (h ^ b as u64).wrapping_mul(0x100000001b3); }
        format!("{h:016x}")
    }

    pub fn bg_budget_ok(&self, kind: &str, max_runs_24h: i64) -> bool {
        if max_runs_24h <= 0 { return false; }
        let since = now().saturating_sub(86_400_000);
        let n = match kind {
            "continuous" => self.db.get("select count(*) as n from requests where node='continuous' and at>=?", args!(since)),
            other => self.db.get("select count(*) as n from log where who=? and at>=?", args!(other, since)),
        }.and_then(|r| r["n"].as_i64()).unwrap_or(0);
        n < max_runs_24h
    }

    pub fn project_dir(&self, slug: &str) -> Result<PathBuf, String> {
        let clean = slug.trim();
        if clean.is_empty() || clean.contains("..") || clean.contains('/') || clean.contains('\\') {
            return Err("Give a valid project slug.".into());
        }
        Ok(self.state.join("work").join(clean))
    }

    pub(crate) fn cwd(&self, task: &Value) -> PathBuf {
        let proj = s(&task["project"]);
        let cwd = if let Some(r) = &self.repo {
            if list(&task["nodes"]).iter().any(|n| n == "hive") { r.clone() } else { self.project_cwd(&proj, &s(&task["id"])) }
        } else {
            self.project_cwd(&proj, &s(&task["id"]))
        };
        std::fs::create_dir_all(&cwd).ok();
        cwd
    }

    fn project_cwd(&self, proj: &str, task_id: &str) -> PathBuf {
        if !proj.is_empty() {
            if proj.eq_ignore_ascii_case("hive") {
                if let Some(r) = &self.repo {
                    if r.is_dir() { return r.clone(); }
                }
            }
            if let Ok(dir) = self.project_dir(proj) {
                if dir.is_dir() {
                    return dir;
                }
            }
            if let Some(p) = self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj)).map(|r| s(&r["path"])).filter(|p| !p.is_empty()) {
                let pb = PathBuf::from(&p);
                if pb.is_dir() {
                    return pb;
                }
                // Cross-device fallback: Mac path `/Users/.../<repo>` -> VM checkout `/opt/<repo>` or `/home/ubuntu/<repo>`.
                if let Some(base) = p.rsplit('/').next().filter(|b| !b.is_empty()) {
                    for cand in [PathBuf::from("/opt").join(base), PathBuf::from("/home/ubuntu").join(base)] {
                        if cand.is_dir() { return cand; }
                    }
                }
            }
        }
        self.state.join("work").join(task_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};

    #[test]
    fn resolve_engine_stays_on_self_without_engine_file_and_blocks_system_clis_when_isolated() {
        let dir = std::env::temp_dir().join(format!("hive-eng-iso-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude.sh").to_string_lossy().into_owned();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Claude { cmd: fake_cli.clone(), env: vec![] }, "t".into(), "http://127.0.0.1:1".into());
        let cmd_of = |r: Result<Engine, String>| r.map(|e| match e { Engine::Claude { cmd, .. } => ("claude", cmd), Engine::Codex { cmd, .. } => ("codex", cmd), Engine::Antigravity { cmd, .. } => ("antigravity", cmd) });
        assert_eq!(cmd_of(hive.resolve_engine_with("", false)).unwrap(), ("claude", fake_cli.clone()));
        assert_eq!(cmd_of(hive.resolve_engine_with("auto", false)).unwrap(), ("claude", fake_cli.clone()));
        std::fs::write(dir.join("engine"), "codex").unwrap();
        assert_eq!(cmd_of(hive.resolve_engine_with("", true)).unwrap(), ("claude", fake_cli.clone()));
        assert_eq!(cmd_of(hive.resolve_engine_with("auto", true)).unwrap(), ("claude", fake_cli.clone()));
        assert_eq!(cmd_of(hive.resolve_engine_with("claude", true)).unwrap(), ("claude", fake_cli));
        assert!(cmd_of(hive.resolve_engine_with("codex", true)).unwrap_err().contains("real system CLI disabled in test mode"));
        assert!(cmd_of(hive.resolve_engine_with("antigravity", true)).unwrap_err().contains("real system CLI disabled in test mode"));
        assert_eq!(hive.fallback_provider_with("claude", true), None);
        #[cfg(unix)] {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", "sleep 30"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            hive_protocol::process::configure_process_group(&mut c);
            let child = c.spawn().unwrap(); let pid = child.id();
            hive.running.lock().unwrap().insert(999, Arc::new(Mutex::new(Some(child))));
            hive.shutdown_children();
            assert!(hive.running.lock().unwrap().is_empty() && !Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success()));
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
