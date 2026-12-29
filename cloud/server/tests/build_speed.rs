//! Deterministic tests for Rust build speed env injection (`sccache`, shared `SCCACHE_DIR`,
//! `CARGO_INCREMENTAL=0`, caller `RUSTC_WRAPPER` preservation, and low-core Linux `CARGO_BUILD_JOBS` cap).

use hive_server::hive::runner::{
    build_env_for_host, compute_build_env, find_sccache_in, BuildEnvConfig,
    DEFAULT_SCCACHE_CACHE_SIZE,
};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("hive-build-speed-{tag}-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_executable(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn env_map(pairs: Vec<(String, String)>) -> HashMap<String, String> {
    pairs.into_iter().collect()
}

#[test]
fn find_sccache_discovers_on_path_or_fallbacks_and_skips_non_executable() {
    let tmp = TempDir::new("find");
    let bin_name = if cfg!(windows) { "sccache.exe" } else { "sccache" };

    // Non-executable file on PATH is ignored (on Unix).
    let path_dir1 = tmp.path().join("bin1");
    std::fs::create_dir_all(&path_dir1).unwrap();
    let non_exec = path_dir1.join(bin_name);
    std::fs::write(&non_exec, "not executable").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    let fallback_bin = tmp.path().join("fallback").join(bin_name);
    make_executable(&fallback_bin);

    let empty_dir = tmp.path().join("empty");
    std::fs::create_dir_all(&empty_dir).unwrap();
    assert_eq!(find_sccache_in(Some(empty_dir.as_os_str()), &[]), None);
    assert_eq!(find_sccache_in(Some(empty_dir.as_os_str()), std::slice::from_ref(&fallback_bin)), Some(fallback_bin.clone()));
    let (path_dir2, path_bin) = (tmp.path().join("bin2"), tmp.path().join("bin2").join(bin_name));
    make_executable(&path_bin);
    let empty_then_bin2: OsString = std::env::join_paths([&empty_dir, &path_dir2]).unwrap();
    assert_eq!(find_sccache_in(Some(empty_then_bin2.as_os_str()), std::slice::from_ref(&fallback_bin)), Some(path_bin.clone()));
    let joined_path: OsString = std::env::join_paths([&path_dir1, &path_dir2]).unwrap();
    #[cfg(unix)]
    assert_eq!((find_sccache_in(Some(path_dir1.as_os_str()), std::slice::from_ref(&fallback_bin)), find_sccache_in(Some(joined_path.as_os_str()), std::slice::from_ref(&fallback_bin))), (Some(fallback_bin.clone()), Some(path_bin)));
    #[cfg(windows)]
    assert_eq!(find_sccache_in(Some(joined_path.as_os_str()), std::slice::from_ref(&fallback_bin)), Some(non_exec));
}

#[test]
fn injects_sccache_with_writable_shared_dir_and_falls_back_to_state_dir() {
    let tmp = TempDir::new("inject");
    let sccache = tmp.path().join("bin/sccache");
    make_executable(&sccache);

    let shared = tmp.path().join("shared-cache");
    std::fs::create_dir_all(&shared).unwrap();
    let state = tmp.path().join("state");
    std::fs::create_dir_all(&state).unwrap();

    // Writable shared cache dir is preferred.
    let cfg = BuildEnvConfig {
        sccache_bin: Some(sccache.clone()),
        shared_sccache_dir: Some(shared.clone()),
        state_dir: state.clone(),
        cpu_count: 8,
        is_linux: false,
    };
    let injected = env_map(compute_build_env(&[], &cfg));
    assert_eq!(injected.get("RUSTC_WRAPPER").map(String::as_str), Some(sccache.to_string_lossy().as_ref()));
    assert_eq!(injected.get("SCCACHE_DIR").map(String::as_str), Some(shared.to_string_lossy().as_ref()));
    assert_eq!(injected.get("SCCACHE_CACHE_SIZE").map(String::as_str), Some(DEFAULT_SCCACHE_CACHE_SIZE));
    assert_eq!(injected.get("CARGO_INCREMENTAL").map(String::as_str), Some("0"));
    assert!(!injected.contains_key("CARGO_BUILD_JOBS"));

    // Missing shared cache dir falls back to `<state_dir>/sccache` and creates it.
    let missing_shared = tmp.path().join("does-not-exist");
    let cfg_fallback = BuildEnvConfig {
        sccache_bin: Some(sccache),
        shared_sccache_dir: Some(missing_shared),
        state_dir: state.clone(),
        cpu_count: 8,
        is_linux: true,
    };
    let injected_fb = env_map(compute_build_env(&[], &cfg_fallback));
    let expected_fb = state.join("sccache");
    assert_eq!(injected_fb.get("SCCACHE_DIR").map(String::as_str), Some(expected_fb.to_string_lossy().as_ref()));
    assert!(expected_fb.is_dir(), "fallback sccache dir should be created");
    assert!(!injected_fb.contains_key("CARGO_BUILD_JOBS"));
}

#[test]
fn respects_existing_rustc_wrapper_and_custom_sccache_overrides() {
    let tmp = TempDir::new("override");
    let sccache = tmp.path().join("bin/sccache");
    make_executable(&sccache);
    let cfg = BuildEnvConfig {
        sccache_bin: Some(sccache.clone()),
        shared_sccache_dir: Some(tmp.path().join("shared")),
        state_dir: tmp.path().join("state"),
        cpu_count: 8,
        is_linux: false,
    };

    // Custom RUSTC_WRAPPER prevents injecting sccache, SCCACHE_DIR, and CARGO_INCREMENTAL.
    let existing_custom = vec![("RUSTC_WRAPPER".into(), "/custom/rustc-wrapper".into())];
    assert!(compute_build_env(&existing_custom, &cfg).is_empty());

    // Explicit empty RUSTC_WRAPPER="" opts out cleanly.
    let existing_opt_out = vec![("RUSTC_WRAPPER".into(), String::new())];
    assert!(compute_build_env(&existing_opt_out, &cfg).is_empty());

    // Caller-provided SCCACHE_DIR, SCCACHE_CACHE_SIZE, and CARGO_INCREMENTAL are preserved.
    let existing_partial = vec![
        ("SCCACHE_DIR".into(), "/custom/cache".into()),
        ("SCCACHE_CACHE_SIZE".into(), "8G".into()),
        ("CARGO_INCREMENTAL".into(), "1".into()),
    ];
    let injected = env_map(compute_build_env(&existing_partial, &cfg));
    assert_eq!(injected.get("RUSTC_WRAPPER").map(String::as_str), Some(sccache.to_string_lossy().as_ref()));
    assert!(!injected.contains_key("SCCACHE_DIR"));
    assert!(!injected.contains_key("SCCACHE_CACHE_SIZE"));
    assert!(!injected.contains_key("CARGO_INCREMENTAL"));
}

#[test]
fn leaves_sccache_unset_when_absent_and_caps_cargo_build_jobs_on_low_core_linux() {
    let tmp = TempDir::new("absent-and-jobs");
    let state = tmp.path().join("state");
    std::fs::create_dir_all(&state).unwrap();

    // Absent sccache on high-core Linux injects nothing.
    let cfg_absent = BuildEnvConfig {
        sccache_bin: None,
        shared_sccache_dir: None,
        state_dir: state.clone(),
        cpu_count: 4,
        is_linux: true,
    };
    assert!(compute_build_env(&[], &cfg_absent).is_empty());

    // Non-existent sccache path also injects nothing.
    let cfg_missing_bin = BuildEnvConfig {
        sccache_bin: Some(tmp.path().join("no-such-sccache")),
        shared_sccache_dir: None,
        state_dir: state.clone(),
        cpu_count: 4,
        is_linux: true,
    };
    assert!(compute_build_env(&[], &cfg_missing_bin).is_empty());

    // Low-core Linux VM (2 CPUs) sets CARGO_BUILD_JOBS=2 even without sccache.
    let cfg_2cpu = BuildEnvConfig {
        sccache_bin: None,
        shared_sccache_dir: None,
        state_dir: state.clone(),
        cpu_count: 2,
        is_linux: true,
    };
    assert_eq!(env_map(compute_build_env(&[], &cfg_2cpu)).get("CARGO_BUILD_JOBS").map(String::as_str), Some("2"));

    // 1-CPU Linux VM sets CARGO_BUILD_JOBS=1.
    let cfg_1cpu = BuildEnvConfig { cpu_count: 1, ..cfg_2cpu.clone() };
    assert_eq!(env_map(compute_build_env(&[], &cfg_1cpu)).get("CARGO_BUILD_JOBS").map(String::as_str), Some("1"));

    // Respects caller-specified CARGO_BUILD_JOBS on low-core Linux.
    let preset_jobs = vec![("CARGO_BUILD_JOBS".into(), "4".into())];
    assert!(compute_build_env(&preset_jobs, &cfg_2cpu).is_empty());

    // Does not cap non-Linux hosts.
    let cfg_non_linux = BuildEnvConfig { is_linux: false, ..cfg_2cpu };
    assert!(compute_build_env(&[], &cfg_non_linux).is_empty());

    // Host helper executes cleanly with explicit RUSTC_WRAPPER override.
    let host_env = env_map(build_env_for_host(&state, &[("RUSTC_WRAPPER".into(), String::new())]));
    assert!(!host_env.contains_key("RUSTC_WRAPPER"));
    assert!(!host_env.contains_key("SCCACHE_DIR"));
}

#[test]
fn warm_worker_pool_reuses_agy_homes_scrubs_tokens_refreshes_on_home_change_and_caches_schemas() {
    use hive_server::hive::warm_pool::WarmWorkerPool;
    let tmp = TempDir::new("warm-pool");
    let state = tmp.path().join("state");
    let home = tmp.path().join("fake-home");
    std::fs::create_dir_all(home.join(".gemini/antigravity")).unwrap();
    std::fs::create_dir_all(home.join(".gemini/config")).unwrap();
    std::fs::write(home.join(".bashrc"), "export X=1\n").unwrap();
    std::fs::write(home.join(".gemini/antigravity/auth.json"), "{\"ok\":true}").unwrap();
    let env = vec![("HOME".into(), home.to_string_lossy().into_owned()), ("RUSTC_WRAPPER".into(), String::new())];

    let pool = WarmWorkerPool::with_max_slots(state.clone(), 1);
    assert_eq!(pool.prewarm_agy_homes(&env, 2), 1);
    assert_eq!(pool.stats()["prewarmed"].as_u64(), Some(1));

    // First acquire hits prewarmed slot-0 without re-seeding; token is written to both mcp_config.json files.
    let (lease1, env1) = pool.acquire_agy_home(&env, "tok1", Some("http://127.0.0.1:8790/mcp/tok1")).unwrap();
    let l1 = lease1.expect("lease1");
    let p1 = l1.path().to_path_buf();
    assert_eq!(env_map(env1).get("HOME").map(String::as_str), Some(p1.to_string_lossy().as_ref()));
    assert!(std::fs::read_to_string(p1.join(".gemini/antigravity/mcp_config.json")).unwrap().contains("tok1"));
    assert!(std::fs::read_to_string(p1.join(".gemini/config/mcp_config.json")).unwrap().contains("tok1"));
    assert_eq!(pool.stats()["warm_hits"].as_u64(), Some(1));

    // Concurrent second acquire overflows to an ephemeral directory that is removed on Drop.
    let (lease_ov, _) = pool.acquire_agy_home(&env, "tok2", Some("http://127.0.0.1:8790/mcp/tok2")).unwrap();
    let ov_path = lease_ov.as_ref().unwrap().path().to_path_buf();
    assert_ne!(ov_path, p1);
    assert_eq!(pool.stats()["overflows"].as_u64(), Some(1));
    drop(lease_ov);
    assert!(!ov_path.exists(), "overflow ephemeral home must be deleted on drop");

    // Dropping pooled lease scrubs auth token from mcp_config.json and returns slot to pool.
    drop(l1);
    assert!(!std::fs::read_to_string(p1.join(".gemini/antigravity/mcp_config.json")).unwrap().contains("tok1"));
    assert_eq!(pool.stats()["in_use_slots"].as_u64(), Some(0));

    // Mutating real $HOME triggers fingerprint refresh on next acquire so new dotfiles appear.
    std::fs::write(home.join(".new-dotfile"), "fresh").unwrap();
    let (l3, _) = pool.acquire_agy_home(&env, "tok3", Some("http://127.0.0.1:8790/mcp/tok3")).unwrap();
    let l3 = l3.unwrap();
    assert_eq!((l3.path(), pool.stats()["warm_misses"].as_u64()), (p1.as_path(), Some(1)));
    #[cfg(unix)]
    assert!(l3.path().join(".new-dotfile").symlink_metadata().is_ok());
    drop(l3);

    // Wiping a pooled slot while leased (e.g., external hygiene) must NOT leave an unlinked ghost dir after Drop;
    // the next acquire must detect missing symlinks (like .gemini/antigravity-cli OAuth dir) and re-seed cleanly.
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    std::fs::write(home.join(".gemini/antigravity-cli/antigravity-oauth-token"), "tok").unwrap();
    let (l4, _) = pool.acquire_agy_home(&env, "tok4", Some("http://127.0.0.1:8790/mcp/tok4")).unwrap();
    let l4 = l4.unwrap();
    let p4 = l4.path().to_path_buf();
    std::fs::remove_dir_all(&p4).unwrap();
    drop(l4);
    assert!(!p4.join(".gemini/antigravity").exists(), "Drop must not recreate an empty shell inside a wiped slot");
    let (l5, _) = pool.acquire_agy_home(&env, "tok5", Some("http://127.0.0.1:8790/mcp/tok5")).unwrap();
    let l5 = l5.unwrap();
    #[cfg(unix)]
    assert!(l5.path().join(".gemini/antigravity-cli").symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()), "re-seeded slot must symlink .gemini/antigravity-cli");
    assert!(l5.path().join(".gemini/antigravity-cli/antigravity-oauth-token").is_file());
    drop(l5);

    // Content-addressed schema cache & build env cache hit on second call, and orphan slots are cleaned.
    let s1 = pool.cached_schema("end", r#"{"type":"object"}"#).unwrap();
    let s2 = pool.cached_schema("end", r#"{"type":"object"}"#).unwrap();
    assert_eq!(s1, s2);
    let _ = pool.cached_build_env(&env);
    let _ = pool.cached_build_env(&env);
    let orphan = state.join("agy-home-pool/slot-99");
    std::fs::create_dir_all(&orphan).unwrap();
    assert_eq!(pool.cleanup_orphaned_slots(), 1);
    assert!(!orphan.exists());
    let st = pool.stats();
    assert_eq!((st["schema_hits"].as_u64(), st["build_env_hits"].as_u64()), (Some(1), Some(1)));
}
