//! Provider quota probing and caching (Antigravity CLI usage + Codex rollout rate limits).
use crate::{db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

pub(crate) fn codex_homes(hive: &Hive) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![hive.state.join("codex")];
    for (k, v) in crate::setup::engine_env(&hive.state, "codex") {
        if k == "CODEX_HOME" && !v.is_empty() {
            dirs.insert(0, std::path::PathBuf::from(v));
        }
    }
    if !cfg!(test) && !Hive::test_engine_isolated() {
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(std::path::PathBuf::from(home).join(".codex"));
        }
    }
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter().filter(|d| d.is_dir() && seen.insert(d.clone())).collect()
}

pub(crate) fn provider_quotas(hive: &Hive, refresh: bool) -> Value {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<(i64, Value)>> = OnceLock::new();
    let isolated = cfg!(test) || Hive::test_engine_isolated();
    let (cache, ts) = (CACHE.get_or_init(|| Mutex::new((0, Value::Null))), now());
    if !hive.is_stub() && !isolated && !refresh {
        if let Ok(g) = cache.lock() {
            if g.0 > 0 && ts - g.0 < 60_000 && g.1.is_object() {
                return g.1.clone();
            }
        }
    }
    let mut providers = serde_json::Map::new();
    if let Some(snap) = hive
        .db
        .get("select data_json from objects where kind='quota_snapshot' and status!='deleted' order by updated desc, id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok())
    {
        if let Some(pm) = snap["providers"].as_object() {
            for (k, v) in pm {
                providers.insert(k.clone(), v.clone());
            }
        }
    }
    if !hive.is_stub() {
        let agy_bin = if isolated {
            crate::setup::find_bin(&hive.state, "agy")
                .filter(|p| p.starts_with(&hive.state))
                .map(|p| p.to_string_lossy().into_owned())
        } else {
            Some(
                std::env::var("HIVE_AGY_BIN")
                    .ok()
                    .filter(|v| !v.is_empty())
                    .or_else(|| crate::setup::find_bin(&hive.state, "agy").map(|p| p.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "agy".into()),
            )
        };
        if let Some(agy_bin) = agy_bin {
            let agy_ready = std::process::Command::new(&agy_bin)
                .args(["login", "--status"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            let mut cmd = std::process::Command::new(&agy_bin);
            cmd.args(["usage", "--json"]);
            if agy_ready {
                if let Ok((true, out, _)) = hive_protocol::run_timed_cmd(cmd, 8) {
                    if let Ok(parsed) = serde_json::from_str::<Value>(out.trim()) {
                        let mut buckets = Vec::new();
                        for g in parsed["command"]["data"]["groups"].as_array().into_iter().flatten() {
                            let gname = s(&g["name"]);
                            for b in g["buckets"].as_array().into_iter().flatten().filter(|b| b["disabled"] != true) {
                                buckets.push(json!({
                                    "group": gname,
                                    "id": s(&b["id"]),
                                    "label": format!("{gname} {}", s(&b["name"]).replace(" Limit Remaining", "")),
                                    "window": s(&b["window"]),
                                    "remaining_pct": (b["remaining_fraction"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 100.0).round() as i64,
                                    "reset_time": s(&b["reset_time"]),
                                    "description": s(&b["description"])
                                }));
                            }
                        }
                        providers.insert("antigravity".into(), json!({"available": true, "source": "agy usage --json", "buckets": buckets}));
                    }
                }
            }
        }
        let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
        for home in codex_homes(hive) {
            for y in std::fs::read_dir(home.join("sessions")).into_iter().flatten().flatten() {
                for m in std::fs::read_dir(y.path()).into_iter().flatten().flatten() {
                    for d in std::fs::read_dir(m.path()).into_iter().flatten().flatten() {
                        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                            let p = f.path();
                            if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                                if let Ok(mt) = p.metadata().and_then(|md| md.modified()) {
                                    if newest.as_ref().is_none_or(|(prev, _)| mt > *prev) {
                                        newest = Some((mt, p));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some((_, p)) = newest {
            use std::io::{Read, Seek, SeekFrom};
            if let Ok(mut f) = std::fs::File::open(&p) {
                let _ = f.seek(SeekFrom::Start(f.metadata().map(|m| m.len()).unwrap_or(0).saturating_sub(262_144)));
                let mut buf = Vec::new();
                if f.read_to_end(&mut buf).is_ok() {
                    for line in String::from_utf8_lossy(&buf).lines().rev().filter(|l| l.contains("rate_limits")) {
                        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                        let rl = if v["payload"]["rate_limits"].is_object() {
                            &v["payload"]["rate_limits"]
                        } else if v["rate_limits"].is_object() {
                            &v["rate_limits"]
                        } else {
                            continue;
                        };
                        let buckets: Vec<Value> = [("primary", "Primary"), ("secondary", "Secondary")]
                            .into_iter()
                            .filter_map(|(k, label)| {
                                let obj = rl[k].as_object()?;
                                let (rem, mins) = (
                                    (100.0 - obj.get("used_percent").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 100.0)).round() as i64,
                                    obj.get("window_minutes").and_then(Value::as_i64).unwrap_or(0),
                                );
                                let win = if mins >= 10080 {
                                    format!("{}d", mins / 1440)
                                } else if mins >= 60 {
                                    format!("{}h", mins / 60)
                                } else {
                                    format!("{mins}m")
                                };
                                Some(json!({"group": "Codex", "id": format!("codex-{k}"), "label": format!("Codex {label} ({win})"), "window": win, "remaining_pct": rem, "resets_at": obj.get("resets_at").and_then(Value::as_i64).unwrap_or(0)}))
                            })
                            .collect();
                        if !buckets.is_empty() {
                            providers.insert(
                                "codex".into(),
                                json!({"available": true, "source": "codex rollout rate_limits", "plan": s(&rl["plan_type"]), "credits": rl["credits"], "sampled_at": s(&v["timestamp"]), "buckets": buckets}),
                            );
                            break;
                        }
                    }
                }
            }
        }
    }
    let out = json!({"updated_at": ts, "providers": providers});
    if !hive.is_stub() && !isolated {
        if let Ok(mut g) = cache.lock() {
            *g = (ts, out.clone());
        }
    }
    out
}
