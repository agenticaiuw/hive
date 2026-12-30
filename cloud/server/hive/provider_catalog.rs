//! Live provider model/effort discovery, disk-backed SWR cache, and catalog accessors.
use super::{
    automatic_model, discover_agy_models, display_models, parse_codex_model_efforts,
    parse_codex_models, parse_help_efforts, provider_default, push_unique, sort_efforts,
    static_raw_models, strip_effort_suffix, Hive, ModelCatalog, MODEL_CACHE_TTL, PLANNER_MODEL,
};
use crate::db::now;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

type DiskModelCatalog = (i64, Vec<String>, HashMap<String, Vec<String>>);

impl Hive {
    fn probe_cli_help_efforts_in(state: &Path, is_stub: bool, provider: &str) -> Vec<String> {
        if is_stub { return vec![]; }
        let Some(bin) = crate::setup::find_bin(state, provider) else { return vec![] };
        if (cfg!(test) || Self::test_engine_isolated()) && !bin.starts_with(state) { return vec![]; }
        let Ok(out) = Command::new(bin).arg("--help").env("BROWSER", "/usr/bin/false").envs(crate::setup::engine_env(state, provider)).output() else { return vec![] };
        parse_help_efforts(&format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    // Read the same profile the subprocess uses, including on Windows.
    fn provider_dir_in(state: &Path, is_stub: bool, provider: &str, variable: &str) -> PathBuf {
        if is_stub || cfg!(test) || Self::test_engine_isolated() {
            return state.join(provider);
        }
        crate::setup::engine_env(state, provider).into_iter()
            .find(|(key, _)| key == variable).map(|(_, value)| PathBuf::from(value))
            .or_else(|| std::env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| crate::setup::home().join(format!(".{provider}")))
    }

    fn read_disk_catalog(state: &Path, provider: &str) -> Option<DiskModelCatalog> {
        let root: Value = serde_json::from_str(&std::fs::read_to_string(state.join("provider-catalog-cache.json")).ok()?).ok()?;
        let e = root.get(provider)?;
        let models: Vec<String> = e["models"].as_array()?.iter().filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(String::from)).collect();
        if models.is_empty() { return None; }
        let effs = e["efforts"].as_object().into_iter().flatten().filter_map(|(k, v)| {
            let vals: Vec<String> = v.as_array()?.iter().filter_map(|x| x.as_str().filter(|s| !s.is_empty()).map(String::from)).collect();
            (!vals.is_empty()).then(|| (k.clone(), vals))
        }).collect();
        Some((e["updated_ms"].as_i64().unwrap_or(0), models, effs))
    }

    fn update_disk_catalog(state: &Path, lock: &Mutex<()>, provider: &str, entry: Option<(&[String], &HashMap<String, Vec<String>>)>) {
        let _g = lock.lock().unwrap();
        let path = state.join("provider-catalog-cache.json");
        let mut root: Value = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
        match entry {
            Some((m, e)) if !m.is_empty() => root[provider] = json!({"updated_ms": now(), "models": m, "efforts": e}),
            None if root.as_object_mut().is_some_and(|m| m.remove(provider).is_some()) => {}
            _ => return,
        }
        let tmp = state.join(format!("provider-catalog-cache.{}.tmp", crate::util::random(8)));
        if std::fs::write(&tmp, root.to_string()).is_ok() && std::fs::rename(&tmp, &path).is_err() { let _ = std::fs::remove_file(&tmp); }
    }

    fn probe_provider_catalog_live(state: &Path, is_stub: bool, provider: &str) -> (Vec<String>, HashMap<String, Vec<String>>) {
        let (mut out, mut effs): (Vec<String>, HashMap<String, Vec<String>>) = (Vec::new(), HashMap::new());
        match provider {
            "antigravity" => {
                if !is_stub {
                    if let Some(bin) = crate::setup::find_bin(state, "antigravity") {
                        let isolated = cfg!(test) || Self::test_engine_isolated();
                        if !isolated || bin.starts_with(state) {
                            let env = crate::setup::engine_env(state, "antigravity");
                            let signed_in = isolated || Command::new(&bin).args(["login", "--status"]).envs(env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
                            if signed_in { out = discover_agy_models(Command::new(&bin).envs(env)); }
                        }
                    }
                }
                let cli_eff = Self::probe_cli_help_efforts_in(state, is_stub, "antigravity");
                if !cli_eff.is_empty() { effs.insert("*".into(), cli_eff); }
            }
            "codex" => {
                if let Ok(text) = std::fs::read_to_string(Self::provider_dir_in(state, is_stub, provider, "CODEX_HOME").join("models_cache.json")) {
                    out = parse_codex_models(&text); effs = parse_codex_model_efforts(&text);
                }
                let mut union: Vec<String> = effs.values().flatten().cloned().collect(); sort_efforts(&mut union);
                if union.is_empty() { union = Self::probe_cli_help_efforts_in(state, is_stub, "codex"); }
                if !union.is_empty() { effs.insert("*".into(), union); }
            }
            "claude" => {
                if let Some(v) = std::fs::read_to_string(Self::provider_dir_in(state, is_stub, provider, "CLAUDE_CONFIG_DIR").join("settings.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                    if let Some(m) = v["model"].as_str() { push_unique(&mut out, m.trim()); }
                    for m in v["availableModels"].as_array().into_iter().flatten().filter_map(Value::as_str) { push_unique(&mut out, m.trim()); }
                }
                let cli_eff = Self::probe_cli_help_efforts_in(state, is_stub, "claude");
                if !cli_eff.is_empty() { effs.insert("*".into(), cli_eff); }
            }
            _ => {}
        }
        if is_stub { for m in static_raw_models(provider) { push_unique(&mut out, m); } }
        else if out.is_empty() { match provider { "codex" => out.push(PLANNER_MODEL.0.into()), "claude" => out.push("sonnet".into()), _ => {} } }
        (out, effs)
    }

    fn normalize_and_cache_catalog(cache: &Mutex<HashMap<String, ModelCatalog>>, provider: &str, out: Vec<String>, mut effs: HashMap<String, Vec<String>>) -> (Vec<String>, HashMap<String, Vec<String>>) {
        if provider == "antigravity" {
            for m in &out { let base = strip_effort_suffix(m); if base != m { push_unique(effs.entry(base.to_string()).or_default(), m[base.len() + 1..].to_ascii_lowercase()); } }
            for v in effs.values_mut() { sort_efforts(v); }
            if !effs.contains_key("*") { let mut all: Vec<String> = effs.values().flatten().cloned().collect(); sort_efforts(&mut all); if !all.is_empty() { effs.insert("*".into(), all); } }
        }
        cache.lock().unwrap().insert(provider.to_string(), (Instant::now(), out.clone(), effs.clone()));
        (out, effs)
    }

    pub(crate) fn invalidate_model_catalog(&self, provider: &str) {
        self.model_cache.lock().unwrap().remove(provider);
        Self::update_disk_catalog(&self.state, &self.catalog_disk_lock, provider, None);
    }

    fn load_provider_catalog(&self, provider: &str) -> (Vec<String>, HashMap<String, Vec<String>>) {
        let had_ram = {
            let g = self.model_cache.lock().unwrap();
            match g.get(provider) {
                Some((at, list, effs)) if at.elapsed() < MODEL_CACHE_TTL => return (list.clone(), effs.clone()),
                Some(_) => true,
                None => false,
            }
        };
        let is_stub = self.is_stub();
        if !is_stub && !had_ram {
            if let Some((updated_ms, models, effs)) = Self::read_disk_catalog(&self.state, provider) {
                let cached = Self::normalize_and_cache_catalog(&self.model_cache, provider, models, effs);
                if now().saturating_sub(updated_ms) >= MODEL_CACHE_TTL.as_millis() as i64 && self.catalog_refreshing.lock().unwrap().insert(provider.to_string()) {
                    let (st, p, cache, refr, lk) = (self.state.clone(), provider.to_string(), self.model_cache.clone(), self.catalog_refreshing.clone(), self.catalog_disk_lock.clone());
                    std::thread::spawn(move || {
                        let (o, e) = Self::probe_provider_catalog_live(&st, false, &p);
                        if !o.is_empty() { let (no, ne) = Self::normalize_and_cache_catalog(&cache, &p, o, e); Self::update_disk_catalog(&st, &lk, &p, Some((&no, &ne))); }
                        refr.lock().unwrap().remove(&p);
                    });
                }
                return cached;
            }
        }
        let (out, effs) = Self::probe_provider_catalog_live(&self.state, is_stub, provider);
        let res = Self::normalize_and_cache_catalog(&self.model_cache, provider, out, effs);
        if !is_stub && !res.0.is_empty() { Self::update_disk_catalog(&self.state, &self.catalog_disk_lock, provider, Some((&res.0, &res.1))); }
        res
    }

    pub fn raw_provider_models(&self, provider: &str) -> Vec<String> { self.load_provider_catalog(provider).0 }
    pub(crate) fn catalog_default(&self, provider: &str) -> Result<(String, String), String> {
        let (_, effort) = provider_default(provider).ok_or("Unknown model provider.")?;
        automatic_model(provider, &self.raw_provider_models(provider), effort)
    }
    #[cfg(test)]
    pub(super) fn cache_provider_catalog(&self, provider: &str, out: Vec<String>, effs: HashMap<String, Vec<String>>) -> (Vec<String>, HashMap<String, Vec<String>>) {
        Self::normalize_and_cache_catalog(&self.model_cache, provider, out, effs)
    }
    #[cfg(test)]
    pub(crate) fn seed_agy_models(&self, slugs: &[&str]) {
        let models = slugs.iter().map(|s| (*s).to_owned()).collect();
        self.cache_provider_catalog("antigravity", models, HashMap::new());
    }
    pub fn provider_models(&self, provider: &str) -> Vec<String> { display_models(provider, &self.raw_provider_models(provider)) }
    pub fn provider_efforts(&self, provider: &str) -> HashMap<String, Vec<String>> { self.load_provider_catalog(provider).1 }
    pub fn all_provider_efforts(&self) -> HashMap<String, HashMap<String, Vec<String>>> {
        ["codex", "claude", "antigravity"].into_iter().map(|p| (p.to_string(), self.provider_efforts(p))).collect()
    }
    pub fn efforts_for(&self, provider: &str, model: &str) -> Vec<String> {
        let map = self.provider_efforts(provider);
        let key = if provider == "antigravity" { strip_effort_suffix(model) } else { model };
        map.get(key).or_else(|| map.get("*")).cloned().unwrap_or_default()
    }
}
