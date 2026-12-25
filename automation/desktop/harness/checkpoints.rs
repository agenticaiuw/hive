//! Git plumbing shadow checkpoints (`refs/hive/checkpoints/<session>`) via ephemeral `GIT_INDEX_FILE`.
//! Zero `.git/index.lock` contention and zero `HEAD` or working-tree side effects.
use serde_json::{json, Value};
use std::{ffi::OsStr, path::{Component, Path, PathBuf}, process::Command, sync::atomic::{AtomicU64, Ordering}, time::{SystemTime, UNIX_EPOCH}};

pub const REF_PREFIX: &str = "refs/hive/checkpoints/";
const MAX_REFS: usize = 50;
const MAX_SESSION_LEN: usize = 48;
const MAX_DIFF_BYTES: usize = 16 * 1024;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo { pub ref_name: String, pub commit_oid: String, pub tree_oid: String }
impl SnapshotInfo { pub fn to_json(&self) -> Value { json!({"created": true, "ref": self.ref_name, "commit": self.commit_oid, "tree": self.tree_oid}) } }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointEntry { pub oid: String, pub ref_name: String, pub timestamp: i64, pub subject: String }
impl CheckpointEntry { pub fn to_json(&self) -> Value { json!({"oid": self.oid, "ref": self.ref_name, "timestamp": self.timestamp, "subject": self.subject}) } }

struct TempIndexGuard(PathBuf);
impl TempIndexGuard {
    fn new(git_dir: &Path, seed: bool) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("hive-shadow-idx-{}-{seq}-{nanos}.idx", std::process::id()));
        if seed && git_dir.join("index").is_file() && std::fs::copy(git_dir.join("index"), &path).is_err() { let _ = std::fs::remove_file(&path); }
        Self(path)
    }
    fn path(&self) -> &Path { &self.0 }
}
impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.as_os_str().to_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    cmd
}
fn run_git(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<Vec<u8>, String> {
    let mut cmd = git_cmd(dir);
    cmd.args(args);
    for (k, v) in env { cmd.env(k, v); }
    let out = cmd.output().map_err(|e| format!("git {} failed: {e}", args.first().copied().unwrap_or("")))?;
    if out.status.success() { return Ok(out.stdout); }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() { format!("git {} exited with {}", args.first().copied().unwrap_or(""), out.status) } else { err })
}
fn git_out(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<String, String> { Ok(String::from_utf8_lossy(&run_git(dir, args, env)?).trim().to_string()) }
fn repo_paths(repo_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let out = repo_dir.exists().then(|| git_cmd(repo_dir).args(["rev-parse", "--show-toplevel", "--git-dir"]).output().ok())??;
    if !out.status.success() { return None; }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let (top, raw) = (PathBuf::from(lines.next()?.trim()), PathBuf::from(lines.next()?.trim()));
    Some((top, if raw.is_absolute() { raw } else { repo_dir.join(raw) }))
}
fn rev_parse(top: &Path, spec: &str) -> Option<String> {
    if spec.is_empty() || spec.starts_with('-') { return None; }
    git_cmd(top).args(["rev-parse", "--verify", "-q", spec]).output().ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty())
}
fn resolve_target(repo_dir: &Path, spec: &str) -> Result<(PathBuf, PathBuf, String), String> {
    let (top, git_dir) = repo_paths(repo_dir).ok_or("not inside a git repository")?;
    let target = rev_parse(&top, &format!("{}^{{commit}}", spec.trim())).ok_or_else(|| format!("unknown checkpoint: {spec}"))?;
    Ok((top, git_dir, target))
}
fn short_oid(oid: &str) -> &str { &oid[..oid.len().min(10)] }

pub fn sanitize_session(session: &str) -> String {
    let (mut slug, mut prev_dash) = (String::with_capacity(session.len().min(MAX_SESSION_LEN)), false);
    for ch in session.chars() {
        if slug.len() >= MAX_SESSION_LEN { break; }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' { slug.push(ch); prev_dash = ch == '-'; }
        else if !slug.is_empty() && !prev_dash { slug.push('-'); prev_dash = true; }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() { "local".into() } else { trimmed.to_string() }
}
fn prune_refs(top: &Path, keep: usize, protect: &str) {
    let Ok(raw) = git_out(top, &["for-each-ref", "--sort=-committerdate", "--format=%(refname)", REF_PREFIX], &[]) else { return };
    let mut kept = usize::from(!protect.is_empty() && raw.lines().any(|l| l.trim() == protect));
    for old in raw.lines().map(str::trim).filter(|l| !l.is_empty() && *l != protect) { if kept < keep { kept += 1; } else { let _ = git_cmd(top).args(["update-ref", "-d", old]).output(); } }
}

pub fn snapshot(repo_dir: &Path, session: &str, label: &str) -> Result<Option<SnapshotInfo>, String> {
    let Some((top, git_dir)) = repo_paths(repo_dir) else { return Ok(None) };
    let ref_name = format!("{REF_PREFIX}{}", sanitize_session(session));
    let tree_oid = {
        let guard = TempIndexGuard::new(&git_dir, true);
        let idx = [("GIT_INDEX_FILE", guard.path().as_os_str())];
        run_git(&top, &["add", "-A"], &idx)?;
        git_out(&top, &["write-tree"], &idx)?
    };
    let prev_ref = rev_parse(&top, &format!("{ref_name}^{{commit}}"));
    if prev_ref.as_deref().and_then(|p| rev_parse(&top, &format!("{p}^{{tree}}"))).as_deref() == Some(tree_oid.as_str()) { return Ok(None); }
    let parent = prev_ref.or_else(|| rev_parse(&top, "HEAD^{commit}"));
    let mut args = vec!["commit-tree", tree_oid.as_str()];
    if let Some(ref p) = parent { args.extend(["-p", p.as_str()]); }
    args.extend(["-m", if label.trim().is_empty() { "checkpoint" } else { label.trim() }]);
    let id = [("GIT_AUTHOR_NAME", OsStr::new("Hive")), ("GIT_AUTHOR_EMAIL", OsStr::new("hive@local")), ("GIT_COMMITTER_NAME", OsStr::new("Hive")), ("GIT_COMMITTER_EMAIL", OsStr::new("hive@local"))];
    let commit_oid = git_out(&top, &args, &id)?;
    run_git(&top, &["update-ref", &ref_name, &commit_oid], &[])?;
    prune_refs(&top, MAX_REFS, &ref_name);
    Ok(Some(SnapshotInfo { ref_name, commit_oid, tree_oid }))
}

pub fn list(repo_dir: &Path, session: Option<&str>, limit: usize) -> Result<Vec<CheckpointEntry>, String> {
    let (top, _) = repo_paths(repo_dir).ok_or("not inside a git repository")?;
    let limit = if limit == 0 { 20 } else { limit };
    let pat = session.map(str::trim).filter(|s| !s.is_empty()).map_or_else(|| REF_PREFIX.to_string(), |s| format!("{REF_PREFIX}{}", sanitize_session(s)));
    let raw = git_out(&top, &["for-each-ref", "--sort=-committerdate", "--format=%(committerdate:unix)%09%(refname)", &pat], &[])?;
    let (head_oid, max_arg, mut entries) = (rev_parse(&top, "HEAD^{commit}"), format!("-n{limit}"), Vec::new());
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let Some((ts_str, ref_name)) = line.split_once('\t') else { continue };
        let tip_ts = ts_str.trim().parse::<i64>().unwrap_or(0);
        if entries.len() >= limit && entries.iter().map(|e: &CheckpointEntry| e.timestamp).min().unwrap_or(i64::MAX) > tip_ts { break; }
        let mut args = vec!["log", &max_arg, "--format=%H\x1f%ct\x1f%s", ref_name, "--not", "--branches", "--tags"];
        if let Some(ref h) = head_oid { args.push(h.as_str()); }
        for row in git_out(&top, &args, &[]).unwrap_or_default().lines().filter(|l| !l.is_empty()) {
            let mut p = row.splitn(3, '\x1f');
            if let (Some(oid), Some(ct), Some(sub)) = (p.next(), p.next(), p.next()) {
                entries.push(CheckpointEntry { oid: oid.into(), ref_name: ref_name.into(), timestamp: ct.parse().unwrap_or(0), subject: sub.into() });
            }
        }
    }
    entries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    entries.truncate(limit);
    Ok(entries)
}

pub fn diff(repo_dir: &Path, target_oid: &str, base: Option<&str>) -> Result<String, String> {
    let (top, _, target) = resolve_target(repo_dir, target_oid)?;
    let base_oid = match base.map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => Some(rev_parse(&top, &format!("{b}^{{commit}}")).ok_or_else(|| format!("unknown base ref: {b}"))?),
        None => rev_parse(&top, &format!("{target}^")),
    };
    let (stat, patch) = match base_oid {
        Some(ref b) => (git_out(&top, &["diff", "--stat", b, &target], &[])?, git_out(&top, &["diff", "-U2", "--no-color", b, &target], &[])?),
        None => (git_out(&top, &["diff-tree", "--root", "--stat", "--no-commit-id", "-r", &target], &[])?, git_out(&top, &["diff-tree", "--root", "-p", "-U2", "--no-color", "--no-commit-id", &target], &[])?),
    };
    if stat.is_empty() && patch.is_empty() { return Ok("(no changes)".into()); }
    let compact = if patch.len() > MAX_DIFF_BYTES {
        let mut end = MAX_DIFF_BYTES;
        while end > 0 && !patch.is_char_boundary(end) { end -= 1; }
        format!("{}\n... (diff truncated at {}B)", &patch[..end], MAX_DIFF_BYTES)
    } else { patch };
    Ok(if stat.is_empty() { compact } else if compact.is_empty() { stat } else { format!("{stat}\n\n{compact}") })
}

fn validate_rel_path(raw: &str) -> Result<String, String> {
    let norm = raw.trim().replace('\\', "/");
    let mut clean = Vec::new();
    for comp in Path::new(norm.trim_start_matches("./")).components() {
        match comp {
            Component::Normal(p) => { let s = p.to_str().ok_or("invalid UTF-8 path")?; if s == ".git" { return Err("refusing to restore into .git".into()); } clean.push(s); }
            _ => return Err(format!("unsafe restore path: {raw}")),
        }
    }
    if clean.is_empty() { Err(format!("unsafe restore path: {raw}")) } else { Ok(clean.join("/")) }
}

pub fn restore(repo_dir: &Path, target_oid: &str, rel_path: Option<&str>) -> Result<String, String> {
    let (top, git_dir, target) = resolve_target(repo_dir, target_oid)?;
    if let Some(raw) = rel_path.map(str::trim).filter(|s| !s.is_empty()) {
        let norm = validate_rel_path(raw)?;
        let bytes = run_git(&top, &["show", &format!("{target}:{norm}")], &[])?;
        let dest = top.join(&norm);
        if let Some(p) = dest.parent() { std::fs::create_dir_all(p).map_err(|e| format!("create dir for {norm}: {e}"))?; }
        std::fs::write(&dest, &bytes).map_err(|e| format!("write {norm}: {e}"))?;
        #[cfg(unix)] if git_out(&top, &["ls-tree", &target, "--", &norm], &[]).is_ok_and(|m| m.starts_with("100755 ")) {
            use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
        }
        return Ok(format!("Restored {norm} ({} bytes) from {}", bytes.len(), short_oid(&target)));
    }
    let guard = TempIndexGuard::new(&git_dir, false);
    let idx = [("GIT_INDEX_FILE", guard.path().as_os_str())];
    run_git(&top, &["read-tree", &target], &idx)?;
    run_git(&top, &["checkout-index", "-a", "-f"], &idx)?;
    let count = git_out(&top, &["ls-tree", "-r", "--name-only", &target], &[])?.lines().filter(|l| !l.is_empty()).count();
    Ok(format!("Restored {count} file(s) from {}", short_oid(&target)))
}

pub fn cli(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "usage: hive checkpoint <snap|list|diff|restore> [--dir <path>] [--session <id>] [--label <msg>] [--path <file>] [--base <oid>] [--limit <n>] [--json]";
    let sub = args.first().map(String::as_str).ok_or(USAGE)?;
    let (mut dir, mut session, mut label, mut path, mut base, mut limit, mut as_json, mut pos) = (std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")), None, "manual".to_string(), None, None, 20usize, false, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" if i + 1 < args.len() => { dir = PathBuf::from(&args[i + 1]); i += 2; }
            "--session" | "-s" if i + 1 < args.len() => { session = Some(args[i + 1].clone()); i += 2; }
            "--label" | "-m" if i + 1 < args.len() => { label = args[i + 1].clone(); i += 2; }
            "--path" | "-p" if i + 1 < args.len() => { path = Some(args[i + 1].clone()); i += 2; }
            "--base" | "-b" if i + 1 < args.len() => { base = Some(args[i + 1].clone()); i += 2; }
            "--limit" | "-n" if i + 1 < args.len() => { limit = args[i + 1].parse().unwrap_or(20); i += 2; }
            "--json" => { as_json = true; i += 1; }
            other if !other.starts_with('-') => { pos.push(other.to_string()); i += 1; }
            other => return Err(format!("unknown flag `{other}`\n{USAGE}")),
        }
    }
    match sub {
        "snap" | "snapshot" => {
            let sess = session.or_else(|| std::env::var("HIVE_SESSION_ID").ok().filter(|s| !s.trim().is_empty())).unwrap_or_else(|| "local".into());
            let lbl = if label == "manual" && !pos.is_empty() { pos.join(" ") } else { label };
            match snapshot(&dir, &sess, &lbl)? {
                Some(info) => Ok(if as_json { info.to_json().to_string() } else { format!("{} {} ({})", short_oid(&info.commit_oid), info.ref_name, short_oid(&info.tree_oid)) }),
                None => Ok(if as_json { json!({"created": false}).to_string() } else { "No changes to checkpoint (or not a git repository).".into() }),
            }
        }
        "list" | "ls" => {
            let rows = list(&dir, session.as_deref(), limit)?;
            Ok(if as_json { Value::Array(rows.iter().map(CheckpointEntry::to_json).collect()).to_string() }
               else if rows.is_empty() { "(no checkpoints)".into() }
               else { rows.iter().map(|e| format!("{} {} {} {}", short_oid(&e.oid), e.timestamp, e.ref_name, e.subject)).collect::<Vec<_>>().join("\n") })
        }
        "diff" => {
            let target = pos.first().ok_or("usage: hive checkpoint diff <oid|ref> [--base <oid>] [--dir <path>] [--json]")?;
            let base_ref = base.or_else(|| pos.get(1).cloned());
            let out = diff(&dir, target, base_ref.as_deref())?;
            Ok(if as_json { json!({"target": target, "base": base_ref, "diff": out}).to_string() } else { out })
        }
        "restore" => {
            let target = pos.first().ok_or("usage: hive checkpoint restore <oid|ref> [--path <rel_path>] [--dir <path>] [--json]")?;
            let summary = restore(&dir, target, path.as_deref())?;
            Ok(if as_json { json!({"restored": true, "target": target, "path": path, "summary": summary}).to_string() } else { summary })
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    struct TempRepo(PathBuf);
    impl TempRepo {
        fn new(tag: &str, init_commit: bool) -> Self {
            let dir = std::env::temp_dir().join(format!("hive-ckpt-{tag}-{}-{}", std::process::id(), TEMP_SEQ.fetch_add(1, Ordering::Relaxed)));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Self(dir);
            r.git(&["init", "-q"]);
            r.git(&["config", "core.autocrlf", "false"]);
            if init_commit {
                std::fs::write(r.0.join(".gitignore"), "*.log\n").unwrap();
                std::fs::write(r.0.join("app.txt"), "original\n").unwrap();
                std::fs::write(r.0.join("keep.txt"), "stay\n").unwrap();
                r.git(&["add", "-A"]);
                r.git(&["-c", "user.name=t", "-c", "user.email=t@local", "commit", "-qm", "init"]);
            }
            r
        }
        fn git(&self, args: &[&str]) -> String { git_out(&self.0, args, &[]).unwrap_or_else(|e| panic!("git {args:?}: {e}")) }
    }
    impl Drop for TempRepo { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn snapshot_isolates_head_status_index_and_deduplicates() {
        let r = TempRepo::new("basic", true);
        std::fs::write(r.0.join("app.txt"), "dirty-v2\n").unwrap();
        std::fs::write(r.0.join("untracked.txt"), "new\n").unwrap();
        std::fs::write(r.0.join("ignored.log"), "skip\n").unwrap();
        std::fs::write(r.0.join("staged.txt"), "staged\n").unwrap();
        r.git(&["add", "staged.txt"]);
        let (head0, st0, idx0) = (r.git(&["rev-parse", "HEAD"]), r.git(&["status", "--porcelain"]), r.git(&["diff", "--cached", "--name-only"]));
        let info = snapshot(&r.0, "s1", "edit app").unwrap().expect("snapshot created");
        assert_eq!((info.ref_name.as_str(), r.git(&["rev-parse", "refs/hive/checkpoints/s1"]).as_str()), ("refs/hive/checkpoints/s1", info.commit_oid.as_str()));
        assert_eq!((r.git(&["rev-parse", "HEAD"]), r.git(&["status", "--porcelain"]), r.git(&["diff", "--cached", "--name-only"])), (head0, st0, idx0));
        assert!(!r.git(&["log", "HEAD", "--format=%H"]).contains(&info.commit_oid));
        let tree = r.git(&["ls-tree", "-r", "--name-only", &info.commit_oid]);
        assert!(tree.contains("app.txt") && tree.contains("untracked.txt") && tree.contains("staged.txt") && !tree.contains("ignored.log"));
        assert_eq!(snapshot(&r.0, "s1", "repeat").unwrap(), None);
        let nongit = std::env::temp_dir().join(format!("hive-ckpt-nongit-{}", std::process::id()));
        std::fs::create_dir_all(&nongit).unwrap();
        assert_eq!(snapshot(&nongit, "s1", "noop").unwrap(), None);
        let _ = std::fs::remove_dir_all(&nongit);
    }

    #[test]
    fn parallel_snapshots_avoid_index_lock_races() {
        let r = TempRepo::new("parallel", true);
        let (root, bar) = (Arc::new(r.0.clone()), Arc::new(Barrier::new(2)));
        let run = |sess: &'static str, file: &'static str| {
            let (d, b) = (Arc::clone(&root), Arc::clone(&bar));
            std::thread::spawn(move || { b.wait(); for i in 0..5 { std::fs::write(d.join(file), format!("{sess}-{i}\n")).unwrap(); snapshot(&d, sess, &format!("r{i}")).unwrap(); } })
        };
        let (t1, t2) = (run("session-a", "a.txt"), run("session-b", "b.txt"));
        t1.join().unwrap(); t2.join().unwrap();
        assert!(rev_parse(&r.0, "refs/hive/checkpoints/session-a").is_some() && rev_parse(&r.0, "refs/hive/checkpoints/session-b").is_some());
    }

    #[test]
    fn list_diff_and_restore_recover_exact_prior_file() {
        let r = TempRepo::new("recover", true);
        std::fs::write(r.0.join("app.txt"), "checkpoint-one\n").unwrap();
        let s1 = snapshot(&r.0, "work/1", "first edit").unwrap().unwrap();
        std::fs::write(r.0.join("app.txt"), "checkpoint-two\n").unwrap();
        std::fs::write(r.0.join("extra.txt"), "added\n").unwrap();
        let s2 = snapshot(&r.0, "work/1", "second edit").unwrap().unwrap();
        std::fs::write(r.0.join("app.txt"), "corrupted\n").unwrap();
        let rows = list(&r.0, Some("work/1"), 10).unwrap();
        assert_eq!((rows.len(), rows[0].oid.as_str(), rows[1].oid.as_str(), rows[1].ref_name.as_str()), (2, s2.commit_oid.as_str(), s1.commit_oid.as_str(), "refs/hive/checkpoints/work-1"));
        let d12 = diff(&r.0, &s2.commit_oid, Some(&s1.commit_oid)).unwrap();
        assert!(d12.contains("app.txt") && d12.contains("-checkpoint-one") && d12.contains("+checkpoint-two") && d12.contains("extra.txt"));
        assert!(diff(&r.0, &s1.commit_oid, None).unwrap().contains("-original"));
        assert!(restore(&r.0, &s1.commit_oid, Some("../escape.txt")).is_err() && restore(&r.0, &s1.commit_oid, Some(".git/HEAD")).is_err());
        assert!(restore(&r.0, &s1.commit_oid, Some("app.txt")).unwrap().contains("app.txt"));
        assert_eq!((std::fs::read_to_string(r.0.join("app.txt")).unwrap(), std::fs::read_to_string(r.0.join("keep.txt")).unwrap()), ("checkpoint-one\n".into(), "stay\n".into()));
        assert!(restore(&r.0, &s2.commit_oid, None).unwrap().contains("file(s)"));
        assert_eq!((std::fs::read_to_string(r.0.join("app.txt")).unwrap(), r.git(&["diff", "--cached", "--name-only"])), ("checkpoint-two\n".into(), String::new()));
    }

    #[test]
    fn unborn_head_pruning_and_cli_work() {
        let r = TempRepo::new("unborn", false);
        std::fs::write(r.0.join("hello.txt"), "orphan\n").unwrap();
        let s = snapshot(&r.0, "init..sess", "first").unwrap().unwrap();
        assert_eq!((s.ref_name.as_str(), list(&r.0, None, 10).unwrap().len()), ("refs/hive/checkpoints/init-sess", 1));
        assert!(diff(&r.0, &s.commit_oid, None).unwrap().contains("+orphan"));
        for i in 0..4 { std::fs::write(r.0.join("hello.txt"), format!("v{i}\n")).unwrap(); snapshot(&r.0, &format!("s-{i}"), "step").unwrap(); }
        prune_refs(&r.0, 2, &format!("{REF_PREFIX}s-3"));
        let rem = git_out(&r.0, &["for-each-ref", "--format=%(refname)", REF_PREFIX], &[]).unwrap();
        assert!(rem.lines().count() == 2 && rem.contains(&format!("{REF_PREFIX}s-3")));
        assert_eq!((sanitize_session("..."), sanitize_session(&"a".repeat(80)).len()), ("local".into(), MAX_SESSION_LEN));
        std::fs::write(r.0.join("hello.txt"), "cli-val\n").unwrap();
        let ds = r.0.to_string_lossy().into_owned();
        let v: Value = serde_json::from_str(&cli(&["snap", "--dir", &ds, "--session", "cli", "--label", "via cli", "--json"].map(String::from)).unwrap()).unwrap();
        let rows: Value = serde_json::from_str(&cli(&["list", "--dir", &ds, "--session", "cli", "--json"].map(String::from)).unwrap()).unwrap();
        assert!(v["created"] == true && rows.as_array().unwrap().len() == 1);
    }
}
