//! Moving a Hive Server to another computer: consistent backup/restore of portable state (database, uploaded files,
//! made-on-demand sites, iPhone pairing, custom prompts) and cleanly retiring the old server so devices switch over.
//! Machine-specific files (binaries, AI engine login, Tailscale node keys) stay per-computer so two servers never collide.
use crate::db::{now, Db};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const MANIFEST: &str = "hive-backup.json";
const LOCAL_SERVER: &str = "http://127.0.0.1:8790";

/// Portable top-level files kept inside `<state>` that move with the owner's Hive.
const PORTABLE_FILES: &[&str] = &[
    "phone-token",
    "iphones",
    "phone-passcode",
    "orchestrator.md",
    "worker.md",
];

/// Portable subdirectories inside `<state>` that move with the owner's Hive.
const PORTABLE_DIRS: &[&str] = &["files", "sites", "developer-pairing"];

fn is_portable(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') || rel.starts_with('/') {
        return false;
    }
    let p = Path::new(rel);
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return false;
    }
    if rel == MANIFEST || rel == "hive.db" || PORTABLE_FILES.contains(&rel) {
        return true;
    }
    PORTABLE_DIRS.iter().any(|d| rel.starts_with(&format!("{d}/")) && rel.len() > d.len() + 1)
}

fn is_secret_path(rel: &str) -> bool {
    rel == "phone-token" || rel == "phone-passcode" || rel.starts_with("developer-pairing/")
}

/// Snapshots the live Hive Server state into a portable POSIX ustar `.tar` archive.
pub fn export(db: &Db, state: &Path) -> Result<Vec<u8>, String> {
    let snap = std::env::temp_dir().join(format!("hive-snap-{}-{}.db", std::process::id(), now()));
    std::fs::remove_file(&snap).ok();
    db.vacuum_into(&snap)?;
    let db_bytes = std::fs::read(&snap).map_err(|e| format!("Couldn't read database snapshot: {e}"));
    std::fs::remove_file(&snap).ok();
    let db_bytes = db_bytes?;

    let manifest = json!({
        "format": 1,
        "version": hive_protocol::VERSION,
        "created_at": now(),
        "source_os": std::env::consts::OS,
        "source_address": crate::tailnet::address(state),
    });

    let mut out = Vec::with_capacity(db_bytes.len() + 65536);
    tar_append(&mut out, MANIFEST, manifest.to_string().as_bytes())?;
    tar_append(&mut out, "hive.db", &db_bytes)?;

    for name in PORTABLE_FILES {
        let p = state.join(name);
        if p.is_file() {
            if let Ok(bytes) = std::fs::read(&p) {
                tar_append(&mut out, name, &bytes)?;
            }
        }
    }
    for dir in PORTABLE_DIRS {
        let root = state.join(dir);
        if root.is_dir() {
            collect_dir(&root, dir, &mut out)?;
        }
    }
    // Two 512-byte zero blocks terminate a POSIX tar archive.
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

fn collect_dir(dir: &Path, prefix: &str, out: &mut Vec<u8>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("Couldn't read {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') { continue; }
        let rel = format!("{prefix}/{name}");
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() { continue; }
        if meta.is_dir() {
            collect_dir(&path, &rel, out)?;
        } else if meta.is_file() && is_portable(&rel) {
            let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read {rel}: {e}"))?;
            tar_append(out, &rel, &bytes)?;
        }
    }
    Ok(())
}

/// Validates and restores a portable Hive backup `.tar` into `<state>`.
/// Rejects invalid or tampered archives before modifying anything on disk.
pub fn restore(state: &Path, archive: &[u8]) -> Result<Value, String> {
    let entries = tar_read(archive)?;
    let manifest_raw = entries.get(MANIFEST)
        .ok_or_else(|| "This file isn't a Hive backup (missing manifest).".to_string())?;
    let manifest: Value = serde_json::from_slice(manifest_raw)
        .map_err(|_| "This Hive backup has an unreadable manifest.".to_string())?;
    if manifest["format"].as_u64() != Some(1) {
        return Err("This Hive backup format isn't supported by this server version.".into());
    }
    let db_bytes = entries.get("hive.db")
        .ok_or_else(|| "This Hive backup is missing hive.db.".to_string())?;
    if !db_bytes.starts_with(b"SQLite format 3\0") {
        return Err("This Hive backup's database is invalid.".into());
    }

    std::fs::create_dir_all(state).map_err(|e| format!("Couldn't create {}: {e}", state.display()))?;
    let stage = state.join(format!(".restore-{}-{}", std::process::id(), now()));
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;

    let write_stage = (|| -> Result<(), String> {
        for (rel, bytes) in &entries {
            if rel == MANIFEST { continue; }
            let dst = stage.join(rel);
            if let Some(p) = dst.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
            std::fs::write(&dst, bytes).map_err(|e| format!("Couldn't stage {rel}: {e}"))?;
            if is_secret_path(rel) {
                #[cfg(unix)]
                { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600)).ok(); }
            }
        }
        Ok(())
    })();
    if let Err(e) = write_stage {
        std::fs::remove_dir_all(&stage).ok();
        return Err(e);
    }

    // Swap database cleanly (dropping stale WAL/SHM sidecars so SQLite opens the restored DB cleanly).
    let db_path = state.join("hive.db");
    let db_bak = state.join("hive.db.bak");
    std::fs::remove_file(&db_bak).ok();
    if db_path.exists() { std::fs::rename(&db_path, &db_bak).map_err(|e| e.to_string())?; }
    std::fs::remove_file(state.join("hive.db-wal")).ok();
    std::fs::remove_file(state.join("hive.db-shm")).ok();
    if let Err(e) = std::fs::rename(stage.join("hive.db"), &db_path) {
        if db_bak.exists() { std::fs::rename(&db_bak, &db_path).ok(); }
        std::fs::remove_dir_all(&stage).ok();
        return Err(format!("Couldn't install restored database: {e}"));
    }
    std::fs::remove_file(&db_bak).ok();

    for name in PORTABLE_FILES {
        let staged = stage.join(name);
        let dst = state.join(name);
        if staged.is_file() {
            std::fs::remove_file(&dst).ok();
            std::fs::rename(&staged, &dst).map_err(|e| format!("Couldn't restore {name}: {e}"))?;
        }
    }
    for dir in PORTABLE_DIRS {
        let staged = stage.join(dir);
        let dst = state.join(dir);
        let bak = state.join(format!(".{dir}.bak"));
        std::fs::remove_dir_all(&bak).ok();
        if dst.exists() { std::fs::rename(&dst, &bak).ok(); }
        if staged.is_dir() {
            if let Err(e) = std::fs::rename(&staged, &dst) {
                if bak.exists() { std::fs::rename(&bak, &dst).ok(); }
                std::fs::remove_dir_all(&stage).ok();
                return Err(format!("Couldn't restore {dir}: {e}"));
            }
        }
        std::fs::remove_dir_all(&bak).ok();
    }
    std::fs::remove_dir_all(&stage).ok();

    Ok(json!({
        "ok": true,
        "entries": entries.len().saturating_sub(1),
        "source_os": manifest["source_os"],
        "source_address": manifest["source_address"],
    }))
}

/// CLI helper: exports `<state>` to `dest` without needing the HTTP server to be running.
pub fn export_file(state: &Path, dest: &Path) -> Result<(), String> {
    let db_path = state.join("hive.db");
    if !db_path.exists() {
        return Err(format!("No Hive database found in {}.", state.display()));
    }
    let db = Db::open(&db_path.to_string_lossy());
    let bytes = export(&db, state)?;
    if let Some(p) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    crate::private(dest, &bytes);
    Ok(())
}

/// CLI helper: restores a backup file into `<state>`.
pub fn import_file(state: &Path, src: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(src).map_err(|e| format!("Couldn't read {}: {e}", src.display()))?;
    restore(state, &bytes)
}

/// Rewrites this computer's local Hive desktop app config (`~/.config/hive/node.json`) if it was pointing at the local
/// server (`http://127.0.0.1:8790`), so the app keeps its migrated token and connects to the new server on Tailscale.
pub fn handoff_local_node(conf_path: &Path, moved_to: Option<&str>) -> bool {
    let Ok(raw) = std::fs::read_to_string(conf_path) else { return false };
    let Ok(mut v) = serde_json::from_str::<Value>(&raw) else { return false };
    if v["server"].as_str().map(|s| s.trim_end_matches('/')) != Some(LOCAL_SERVER) {
        return false;
    }
    let next = moved_to.map(|s| s.trim().trim_end_matches('/')).filter(|s| !s.is_empty()).unwrap_or("auto");
    v["server"] = json!(next);
    std::fs::write(conf_path, v.to_string()).is_ok()
}

/// Turns off and disables this computer's background Hive Server service so it stops competing with the new server.
/// When `exit_after` is true, schedules a short delayed exit so an in-flight HTTP response finishes first.
pub fn retire(state: &Path, moved_to: Option<&str>, exit_after: bool) -> Result<(), String> {
    handoff_local_node(&hive_protocol::conf_path("node"), moved_to);
    if let Some(dest) = moved_to.map(str::trim).filter(|s| !s.is_empty()) {
        std::fs::write(state.join("moved-to"), dest).ok();
    }
    #[cfg(target_os = "macos")]
    {
        let plist = PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join("Library/LaunchAgents/app.hive.server.plist");
        std::fs::remove_file(&plist).ok();
        let uid = Command::new("id").arg("-u").output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if !uid.is_empty() {
            let cmd = if exit_after {
                format!("sleep 1; launchctl bootout gui/{uid}/app.hive.server >/dev/null 2>&1 || true")
            } else {
                format!("launchctl bootout gui/{uid}/app.hive.server >/dev/null 2>&1 || true")
            };
            let _ = Command::new("sh").args(["-c", &cmd]).spawn();
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new("reg")
            .args(["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Hive server", "/f"])
            .creation_flags(0x0800_0000)
            .output().ok();
    }
    #[cfg(target_os = "linux")]
    {
        let cmd = if exit_after {
            "sleep 1; systemctl disable --now hive-server >/dev/null 2>&1 || true"
        } else {
            "systemctl disable --now hive-server >/dev/null 2>&1 || true"
        };
        let _ = Command::new("sh").args(["-c", cmd]).spawn();
    }
    if exit_after {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1200));
            std::process::exit(0);
        });
    }
    Ok(())
}

/// Schedules a clean restart of `hive-server` after restoring a backup so SQLite and the phone relay reopen the new state.
pub fn schedule_restart() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(700));
        #[cfg(windows)]
        if let Ok(exe) = std::env::current_exe() {
            use std::os::windows::process::CommandExt;
            let cmd = format!("timeout /t 1 /nobreak >nul & start \"\" \"{}\" run", exe.display());
            Command::new("cmd").args(["/C", &cmd]).creation_flags(0x0800_0000).spawn().ok();
        }
        // Under launchd (KeepAlive=true) and systemd (Restart=always), exiting cleanly closes sockets and restarts at once.
        std::process::exit(0);
    });
}

// ---- minimal POSIX ustar tar writer & reader (no external crate needed) ----

fn tar_append(out: &mut Vec<u8>, name: &str, data: &[u8]) -> Result<(), String> {
    let mut header = [0u8; 512];
    let (prefix, short) = split_tar_path(name)?;
    header[..short.len()].copy_from_slice(short.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_oct = format!("{:011o}\0", data.len());
    if size_oct.len() != 12 { return Err(format!("{name} is too large to archive")); }
    header[124..136].copy_from_slice(size_oct.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    if !prefix.is_empty() {
        header[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    }
    let sum: u32 = header.iter().map(|&b| b as u32).sum();
    let sum_oct = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(sum_oct.as_bytes());

    out.extend_from_slice(&header);
    out.extend_from_slice(data);
    let pad = (512 - (data.len() % 512)) % 512;
    out.resize(out.len() + pad, 0);
    Ok(())
}

fn split_tar_path(path: &str) -> Result<(&str, &str), String> {
    if path.len() <= 100 { return Ok(("", path)); }
    for (i, ch) in path.char_indices() {
        if ch == '/' && i <= 155 && path.len() - i - 1 <= 100 {
            return Ok((&path[..i], &path[i + 1..]));
        }
    }
    Err(format!("Path too long for tar header: {path}"))
}

fn tar_read(buf: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    if buf.len() < 1024 || buf.len() % 512 != 0 {
        return Err("This file isn't a valid tar archive.".into());
    }
    let mut entries = HashMap::new();
    let mut pos = 0;
    while pos + 512 <= buf.len() {
        let hdr = &buf[pos..pos + 512];
        pos += 512;
        if hdr.iter().all(|&b| b == 0) { break; }
        let want_sum = parse_octal(&hdr[148..156])?;
        let mut got_sum: u32 = 0;
        for (i, &b) in hdr.iter().enumerate() {
            got_sum += if (148..156).contains(&i) { b' ' as u32 } else { b as u32 };
        }
        if got_sum as u64 != want_sum {
            return Err("Corrupt Hive backup archive (bad checksum).".into());
        }
        let kind = hdr[156];
        let name_part = cstr(&hdr[0..100])?;
        let prefix_part = cstr(&hdr[345..500])?;
        let full = if prefix_part.is_empty() { name_part } else { format!("{prefix_part}/{name_part}") };
        let size = parse_octal(&hdr[124..136])? as usize;
        let blocks = size.div_ceil(512) * 512;
        if pos + blocks > buf.len() {
            return Err("Truncated Hive backup archive.".into());
        }
        let data = buf[pos..pos + size].to_vec();
        pos += blocks;
        if kind == b'5' { continue; }
        if kind != b'0' && kind != 0 {
            return Err(format!("Unsupported entry type in Hive backup ({full})."));
        }
        if !is_portable(&full) {
            return Err(format!("Backup contains disallowed path: {full}"));
        }
        entries.insert(full, data);
    }
    Ok(entries)
}

fn cstr(b: &[u8]) -> Result<String, String> {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    std::str::from_utf8(&b[..end]).map(String::from).map_err(|_| "Invalid UTF-8 path in backup.".into())
}

fn parse_octal(b: &[u8]) -> Result<u64, String> {
    let s = std::str::from_utf8(b).map_err(|_| "Bad octal field in backup.")?.trim_matches(|c: char| c == '\0' || c == ' ');
    if s.is_empty() { return Ok(0); }
    u64::from_str_radix(s, 8).map_err(|_| "Bad octal number in backup.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args;

    fn tmp(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hive-migrate-{label}-{}-{}", std::process::id(), now()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn export_and_restore_roundtrip_preserves_state_and_skips_machine_files() {
        let src = tmp("src");
        let dst = tmp("dst");
        let db = Db::open(&src.join("hive.db").to_string_lossy());
        db.run("insert into rules(text, quote, scope, at) values(?, ?, ?, ?)", args!("Stay lean", "Stay lean", "", 1));
        db.run("insert into tokens(hash, node, at) values(?, ?, ?)", args!("abc123", "mac:Laptop", 1));
        std::fs::create_dir_all(src.join("files")).unwrap();
        std::fs::write(src.join("files/1-note.txt"), b"hello world").unwrap();
        std::fs::create_dir_all(src.join("sites/demo/sub")).unwrap();
        std::fs::write(src.join("sites/demo/sub/index.html"), b"<h1>hi</h1>").unwrap();
        std::fs::create_dir_all(src.join("developer-pairing")).unwrap();
        std::fs::write(src.join("developer-pairing/dev1.plist"), b"plist").unwrap();
        std::fs::write(src.join("phone-token"), b"phone-secret-token").unwrap();
        std::fs::write(src.join("iphones"), b"00008110-AAA\n").unwrap();
        std::fs::write(src.join("orchestrator.md"), b"custom prompt").unwrap();
        // Machine-specific files that must NEVER be exported:
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("bin/hive-server"), b"binary").unwrap();
        std::fs::write(src.join("engine"), b"claude").unwrap();
        std::fs::create_dir_all(src.join("tailscale")).unwrap();
        std::fs::write(src.join("tailscale/tailscaled.state"), b"secret-wg-key").unwrap();

        // Pre-existing machine-specific files on dst must remain untouched after restore.
        std::fs::write(dst.join("engine"), b"codex").unwrap();
        std::fs::create_dir_all(dst.join("tailscale")).unwrap();
        std::fs::write(dst.join("tailscale/tailscaled.state"), b"dst-wg-key").unwrap();

        let archive = export(&db, &src).unwrap();
        let summary = restore(&dst, &archive).unwrap();
        assert_eq!(summary["ok"], true);

        let restored = Db::open(&dst.join("hive.db").to_string_lossy());
        assert_eq!(restored.get("select text from rules", &[]).unwrap()["text"], "Stay lean");
        assert_eq!(restored.get("select node from tokens where hash='abc123'", &[]).unwrap()["node"], "mac:Laptop");
        assert_eq!(std::fs::read(dst.join("files/1-note.txt")).unwrap(), b"hello world");
        assert_eq!(std::fs::read(dst.join("sites/demo/sub/index.html")).unwrap(), b"<h1>hi</h1>");
        assert_eq!(std::fs::read(dst.join("developer-pairing/dev1.plist")).unwrap(), b"plist");
        assert_eq!(std::fs::read(dst.join("phone-token")).unwrap(), b"phone-secret-token");
        assert_eq!(std::fs::read(dst.join("iphones")).unwrap(), b"00008110-AAA\n");
        assert_eq!(std::fs::read(dst.join("orchestrator.md")).unwrap(), b"custom prompt");
        assert!(!dst.join("bin/hive-server").exists());
        assert_eq!(std::fs::read(dst.join("engine")).unwrap(), b"codex");
        assert_eq!(std::fs::read(dst.join("tailscale/tailscaled.state")).unwrap(), b"dst-wg-key");

        std::fs::remove_dir_all(&src).ok();
        std::fs::remove_dir_all(&dst).ok();
    }

    #[test]
    fn rejects_traversal_and_invalid_archives() {
        let dst = tmp("reject");
        let mut bad = Vec::new();
        tar_append(&mut bad, "../escape.txt", b"nope").unwrap();
        bad.resize(bad.len() + 1024, 0);
        assert!(restore(&dst, &bad).is_err());
        assert!(!dst.join("hive.db").exists());

        let mut bad_db = Vec::new();
        tar_append(&mut bad_db, MANIFEST, br#"{"format":1}"#).unwrap();
        tar_append(&mut bad_db, "hive.db", b"not sqlite").unwrap();
        bad_db.resize(bad_db.len() + 1024, 0);
        assert!(restore(&dst, &bad_db).is_err());

        std::fs::remove_dir_all(&dst).ok();
    }

    #[test]
    fn long_paths_use_ustar_prefix() {
        let long = format!("sites/my-site/{}/index.html", "a".repeat(95));
        assert!(long.len() > 100);
        let mut buf = Vec::new();
        tar_append(&mut buf, &long, b"ok").unwrap();
        buf.resize(buf.len() + 1024, 0);
        let got = tar_read(&buf).unwrap();
        assert_eq!(got.get(&long).unwrap(), b"ok");
    }

    #[test]
    fn handoff_rewrites_only_local_server_config() {
        let d = tmp("handoff");
        let local = d.join("local.json");
        std::fs::write(&local, r#"{"server":"http://127.0.0.1:8790","token":"tok1","id":"mac-1"}"#).unwrap();
        assert!(handoff_local_node(&local, Some("http://hive-1.tail.ts.net/")));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&local).unwrap()).unwrap();
        assert_eq!(v["server"], "http://hive-1.tail.ts.net");
        assert_eq!(v["token"], "tok1");
        assert_eq!(v["id"], "mac-1");

        let remote = d.join("remote.json");
        std::fs::write(&remote, r#"{"server":"http://hive.tail.ts.net","token":"tok2","id":"mac-2"}"#).unwrap();
        assert!(!handoff_local_node(&remote, Some("http://hive-1.tail.ts.net")));

        std::fs::remove_dir_all(&d).ok();
    }
}
