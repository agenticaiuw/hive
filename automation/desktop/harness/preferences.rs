//! A local memory write is not a Hive rule receipt. Never import note contents.
use super::hook_state::{mutate, read_doc};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const NOTES: &str = "extensions/ad_hoc/notes";
const REVIEW: &str = "Local memory changed without a confirmed Hive rule. Save the owner's durable correction via add_rule. If already covered, call get_rules(memory_review=\"R123\") with the matching ID. For facts or other non-rules use memory_review=\"fact\". Never upload private note contents.";

fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(||
        PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default()).join(".codex")
    )
}

fn snapshot(dir: &Path) -> Value {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut files = json!({});
    for file in ["memories", "memories_v2"].into_iter()
        .flat_map(|store| std::fs::read_dir(dir.join(store).join(NOTES))).flatten().flatten() {
        let Ok(meta) = file.metadata() else { continue };
        if !meta.is_file() || file.path().extension().is_none_or(|ext| ext != "md") { continue; }
        let mut key = DefaultHasher::new();
        file.path().hash(&mut key);
        let stamp = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        files[key.finish().to_string()] = json!([meta.len(),stamp]);
    }
    files
}

// Observe just the tool touching the store. Concurrent conversations don't own
// every note that happened to change since their last prompt.
pub(super) fn observe(state: &Path, session: &str, event: &str, input: &Value) {
    if session.is_empty() { return; }
    let watch = event == "PreToolUse" && input.to_string().replace(r"\\", "/").contains(NOTES);
    if watch || read_doc(state)["sessions"][session]["note_watch"].is_object() {
        observe_at(state, session, watch, &codex_home());
    }
}

fn observe_at(state: &Path, session: &str, watch: bool, dir: &Path) {
    let current = snapshot(dir);
    mutate(state, session, |s, _| {
        if let Some(previous) = s.remove("note_watch") {
            if current.as_object().unwrap().iter().any(|(k,v)| previous[k] != *v) && s.remove("rule_receipt").is_none() {
                s.insert("note_pending".into(), json!(true));
            }
        }
        if watch { s.insert("note_watch".into(), current); }
    });
}

pub(super) fn confirmed(state: &Path, session: &str, id: i64) {
    if session.is_empty() || id <= 0 { return; }
    mutate(state, session, |s, _| {
        if s.remove("note_pending").is_none() { s.insert("rule_receipt".into(), json!(id)); }
    });
}

pub(super) fn review(state: &Path, session: &str, decision: &str, rows: &Value) -> Result<(), String> {
    let id = match decision.trim() {
        "" => return Ok(()),
        "fact" => {
            mutate(state, session, |s, _| { s.remove("note_pending"); });
            return Ok(());
        }
        other => other.trim_start_matches('R').parse::<i64>().ok()
            .filter(|&id| id > 0 && rows.as_array().is_some_and(|rs| rs.iter().any(|r| r["id"] == id)))
            .ok_or("Give an existing applicable Hive rule ID or fact for a non-rule.")?,
    };
    confirmed(state, session, id);
    Ok(())
}

pub(super) fn check(state: &Path, session: &str) -> Result<(), String> {
    observe(state, session, "", &Value::Null);
    if super::hook_state::has_flag(state, session, "note_pending") { return Err(REVIEW.into()); }
    Ok(())
}

#[test]
fn note_reviews_are_private_and_scoped_to_one_turn() {
    let home = std::env::temp_dir().join(format!("hive-notes-{}", std::process::id()));
    let state = home.join("state.json");
    let rows = json!([{"id":42}]);
    for store in ["memories", "memories_v2"] {
        let dir = home.join(store).join(NOTES);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str| {
            observe_at(&state,"a",true,&home);
            std::fs::write(dir.join(name),"private contents").unwrap();
            observe_at(&state,"a",false,&home);
        };
        observe_at(&state,"a",true,&home);
        observe_at(&state,"a",false,&home);
        assert!(check(&state,"a").is_ok());
        write("private.md");
        confirmed(&state,"b",42);
        confirmed(&state,"a",0);
        assert!(review(&state,"a","R999",&rows).is_err());
        assert!(check(&state,"a").is_err() && check(&state,"b").is_ok());
        review(&state,"a","R42",&rows).unwrap();
        assert!(check(&state,"a").is_ok());
        confirmed(&state,"a",42);
        write("private-2.md");
        assert!(check(&state,"a").is_ok());
        confirmed(&state,"a",42);
        super::hook_state::record_prompt(&state,"a","next");
        write("private-3.md");
        assert!(check(&state,"a").is_err());
        review(&state,"a","fact",&rows).unwrap();
        assert!(check(&state,"a").is_ok());
        assert!(!std::fs::read_to_string(&state).unwrap().contains("private"));
    }
    std::fs::remove_dir_all(home).unwrap();
}
