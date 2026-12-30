use crate::db::Db;
use std::path::Path;

pub fn export(db: &Db) -> Result<Vec<u8>, String> {
    let snap = std::env::temp_dir().join(format!("hive-snap-{}.db", crate::hive::runner::unique_tag()));
    std::fs::remove_file(&snap).ok();
    db.vacuum_into(&snap)?;
    let bytes = std::fs::read(&snap).map_err(|e| format!("Couldn't read DB snapshot: {e}"));
    std::fs::remove_file(&snap).ok();
    bytes
}

pub fn restore(state: &Path, bytes: &[u8]) -> Result<(), String> {
    if !bytes.starts_with(b"SQLite format 3\0") {
        return Err("Invalid SQLite backup file.".into());
    }
    std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
    let dst = state.join("hive.db");
    let tmp = state.join(format!(".hive-restore-{}.db", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    for suf in ["hive.db-wal", "hive.db-shm"] {
        std::fs::remove_file(state.join(suf)).ok();
    }
    std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())
}

pub fn export_file(state: &Path, dest: &Path) -> Result<(), String> {
    let db_path = state.join("hive.db");
    if !db_path.exists() {
        return Err(format!("No Hive database in {}.", state.display()));
    }
    let bytes = export(&Db::open(&db_path.to_string_lossy()))?;
    let target = if dest.parent().is_some_and(|p| p.as_os_str().is_empty()) {
        std::path::Path::new(".").join(dest)
    } else {
        dest.to_path_buf()
    };
    hive_protocol::write_private_atomic(&target, &bytes).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn import_file(state: &Path, src: &Path) -> Result<(), String> {
    restore(state, &std::fs::read(src).map_err(|e| e.to_string())?)
}
